//! 把使用者選的圖片轉成候選窗的背景（[`Picture`]）或工作列圖示（[`icon::Picture`]）：解碼、轉正、縮小；
//! 背景再淡化到看得清楚字，圖示保留透明的地方。
//! 解碼用 Windows 內建的 WIC，不連網，也不留下原檔的路徑與拍攝資訊。

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use ime_tsf::icon;
use ime_tsf::picture::{MAX_SIDE, Picture};
use windows::Win32::Foundation::{GENERIC_READ, WINCODEC_ERR_BADIMAGE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToUInt32};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::{PCWSTR, Result, w};

/// 選檔時列出的副檔名；都是 Windows 11 內建就能解的。
pub const EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "webp", "bmp", "gif"];

/// 上面這些格式的開頭。
const SIGNATURES: [&[u8]; 5] = [b"\x89PNG", b"\xff\xd8\xff", b"RIFF", b"BM", b"GIF8"];

const UNSUPPORTED: &str = "不支援這種圖片，請改用 PNG、JPEG 或 WebP";
const BROKEN: &str = "這張圖片打不開，檔案可能壞了。請換一張試試";

const EMPTY: &str = "這張圖片整張都是透明的，請換一張試試";

/// 讀成候選窗的背景，透明的地方墊白色；失敗時是要告訴使用者的話。
pub fn read(path: &Path) -> std::result::Result<Picture, String> {
    let (width, height, mut pixels) = open(path, MAX_SIDE)?;
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let white = 255 - pixel[3];
        for v in &mut pixel[..3] {
            *v = v.saturating_add(white);
        }
        pixel[3] = 255;
    }
    Picture::new(width, height, pixels).ok_or_else(|| BROKEN.into())
}

/// 讀成工作列圖示。
pub fn read_icon(path: &Path) -> std::result::Result<icon::Picture, String> {
    let (width, height, pixels) = open(path, icon::Picture::MAX_SIDE)?;
    if pixels.as_chunks::<4>().0.iter().all(|pixel| pixel[3] < 16) {
        return Err(EMPTY.into());
    }
    icon::Picture::new(width, height, pixels).ok_or_else(|| BROKEN.into())
}

/// 寬、高與 BGRA 像素（預乘 alpha）；長邊不超過 `max_side`。
fn open(path: &Path, max_side: u32) -> std::result::Result<(u32, u32, Vec<u8>), String> {
    // 先自己讀一次：WIC 的錯誤分不出是讀不到檔案，還是圖片有問題。
    let file = std::fs::read(path).map_err(|e| format!("讀不到這個檔案：{e}"))?;
    if cut_short(&file) {
        return Err(BROKEN.into());
    }
    decode(path, max_side).map_err(|_| {
        let known = SIGNATURES.iter().any(|s| file.starts_with(s));
        String::from(if known { BROKEN } else { UNSUPPORTED })
    })
}

/// 沒下載完的 PNG 與 JPEG。WIC 照樣會解，只是缺的地方一片黑，所以自己看有沒有結尾。
fn cut_short(file: &[u8]) -> bool {
    let has = |bytes: &[u8], end: &[u8]| bytes.windows(end.len()).any(|w| w == end);
    if file.starts_with(SIGNATURES[0]) {
        return !has(file, b"IEND");
    }
    if !file.starts_with(SIGNATURES[1]) {
        return false;
    }
    // 縮圖也有自己的結尾，要從真正的影像資料（SOS）之後找；結尾後面可能還接著別的東西，例如動態相片。
    let mut at = 2;
    while let Some(&[0xff, marker, high, low]) = file.get(at..at + 4) {
        if marker == 0xda {
            return !has(&file[at..], b"\xff\xd9");
        }
        at += 2 + usize::from(u16::from_be_bytes([high, low]));
    }
    true
}

/// 用完就還的 COM。
struct Com(bool);

impl Com {
    fn new() -> Self {
        // SAFETY: 這條執行緒已經用別的方式初始化過時會失敗，照樣能用，只是不能由我們還。
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: 和成功的 `CoInitializeEx` 成對。
            unsafe { CoUninitialize() };
        }
    }
}

fn decode(path: &Path, max_side: u32) -> Result<(u32, u32, Vec<u8>)> {
    let _com = Com::new();
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: 路徑以 0 結尾；COM 物件在 `_com` 還回去之前就放掉。
    unsafe {
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let decoder = factory.CreateDecoderFromFilename(
            PCWSTR(path.as_ptr()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )?;
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        if width == 0 || height == 0 {
            return Err(WINCODEC_ERR_BADIMAGE.into());
        }
        let scale = (f64::from(max_side) / f64::from(width.max(height))).min(1.0);
        let side = |v: u32| ((f64::from(v) * scale).round() as u32).clamp(1, max_side);
        // 先縮小再做別的，幾千萬像素的照片也不會整張放進記憶體。
        let small = factory.CreateBitmapScaler()?;
        small.Initialize(
            &frame,
            side(width),
            side(height),
            WICBitmapInterpolationModeFant,
        )?;
        let plain = factory.CreateFormatConverter()?;
        plain.Initialize(
            &small,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        let upright = factory.CreateBitmapFlipRotator()?;
        // 旋轉要來回讀好幾次，先放進記憶體。
        let cached = factory.CreateBitmapFromSource(&plain, WICBitmapCacheOnLoad)?;
        upright.Initialize(&cached, orientation(&frame))?;
        upright.GetSize(&mut width, &mut height)?;
        let mut pixels = vec![0; (width * height * 4) as usize];
        upright.CopyPixels(std::ptr::null(), width * 4, &mut pixels)?;
        Ok((width, height, pixels))
    }
}

/// 手機直著拍的照片，存檔時常常是橫的，另外記著要怎麼轉。
unsafe fn orientation(frame: &IWICBitmapFrameDecode) -> WICBitmapTransformOptions {
    // SAFETY: 由呼叫端保證 `frame` 有效。
    let tag = unsafe {
        frame.GetMetadataQueryReader().ok().and_then(|metadata| {
            let mut value = PROPVARIANT::default();
            let jpeg = w!("/app1/ifd/{ushort=274}");
            metadata.GetMetadataByName(jpeg, &mut value).ok()?;
            PropVariantToUInt32(&value).ok()
        })
    };
    match tag {
        Some(2) => WICBitmapTransformFlipHorizontal,
        Some(3) => WICBitmapTransformRotate180,
        Some(4) => WICBitmapTransformFlipVertical,
        Some(5) => WICBitmapTransformOptions(
            WICBitmapTransformRotate270.0 | WICBitmapTransformFlipHorizontal.0,
        ),
        Some(6) => WICBitmapTransformRotate90,
        Some(7) => WICBitmapTransformOptions(
            WICBitmapTransformRotate90.0 | WICBitmapTransformFlipHorizontal.0,
        ),
        Some(8) => WICBitmapTransformRotate270,
        _ => WICBitmapTransformRotate0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(std::path::PathBuf);

    impl Temp {
        fn new(name: &str, bytes: &[u8]) -> Self {
            let id = std::process::id();
            let path = std::env::temp_dir().join(format!("typin-picture-{id}-{name}"));
            std::fs::write(&path, bytes).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    /// 24 位元的 BMP，一個顏色。
    fn bmp(width: u32, height: u32, bgr: [u8; 3]) -> Vec<u8> {
        let row = (width * 3).next_multiple_of(4);
        let size = 54 + row * height;
        let mut file = Vec::from(*b"BM");
        for value in [
            size,
            0,
            54,
            40,
            width,
            height,
            1 | (24 << 16),
            0,
            0,
            0,
            0,
            0,
            0,
        ] {
            file.extend(value.to_le_bytes());
        }
        for _ in 0..height {
            let start = file.len();
            (0..width).for_each(|_| file.extend(bgr));
            file.resize(start + row as usize, 0);
        }
        file
    }

    #[test]
    fn a_large_picture_is_made_smaller() {
        let file = Temp::new("large.bmp", &bmp(2400, 600, [230, 240, 250]));
        let picture = read(&file.0).unwrap();
        assert_eq!((picture.width, picture.height), (MAX_SIDE, 250));
        assert_eq!(picture.pixels[..4], [230, 240, 250, 255]);
        assert!(!picture.dark);
    }

    /// 32 位元、有透明度的 BMP；`pixel` 是每個像素的 BGRA。
    fn clear_bmp(width: u32, height: u32, pixel: [u8; 4]) -> Vec<u8> {
        let mut file = Vec::from(*b"BM");
        let size = 122 + width * height * 4;
        // BITMAPV4HEADER，四個遮罩分別是紅、綠、藍與透明度。
        for value in [
            size,
            0,
            122,
            108,
            width,
            height,
            1 | (32 << 16),
            3,
            0,
            0,
            0,
            0,
            0,
        ] {
            file.extend(value.to_le_bytes());
        }
        for mask in [0x00ff_0000u32, 0xff00, 0xff, 0xff00_0000] {
            file.extend(mask.to_le_bytes());
        }
        file.resize(122, 0);
        (0..width * height).for_each(|_| file.extend(pixel));
        file
    }

    #[test]
    fn an_icon_stays_transparent_and_a_background_does_not() {
        let half = Temp::new("half-clear.bmp", &clear_bmp(300, 150, [0, 0, 255, 128]));
        let icon = read_icon(&half.0).unwrap();
        let red = icon::Picture::new(128, 64, [0, 0, 128, 128].repeat(128 * 64));
        assert_eq!(Some(icon), red);
        assert_eq!(read(&half.0).unwrap().pixels[3], 255);
        let clear = Temp::new("clear.bmp", &clear_bmp(10, 10, [0, 0, 255, 0]));
        assert_eq!(read_icon(&clear.0), Err(EMPTY.into()));
        let words = Temp::new("words.icon.png", b"words");
        assert_eq!(read_icon(&words.0), Err(UNSUPPORTED.into()));
    }

    #[test]
    fn a_file_that_cannot_be_used_says_why() {
        let text = Temp::new("words.png", "這不是圖片".as_bytes());
        assert_eq!(read(&text.0), Err(UNSUPPORTED.into()));
        let mut half = bmp(300, 300, [0, 0, 0]);
        half.truncate(40);
        let half = Temp::new("half.bmp", &half);
        assert_eq!(read(&half.0), Err(BROKEN.into()));
        let png = Temp::new("cut.png", b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR");
        assert_eq!(read(&png.0), Err(BROKEN.into()));
        let mut thumbnail = b"\xff\xd8\xff\xe1\0\x04\xff\xd9".to_vec();
        thumbnail.extend(b"\xff\xda\0\x02 scan");
        assert!(cut_short(&thumbnail));
        thumbnail.extend(b"\xff\xd9 movie");
        assert!(!cut_short(&thumbnail));
        let missing = read(Path::new(r"C:\沒有\這張.png")).unwrap_err();
        assert!(missing.starts_with("讀不到這個檔案"), "{missing}");
    }
}
