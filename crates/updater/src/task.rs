//! 每天檢查一次的 Windows 排程工作。自動更新關著時沒有這個工作，也沒有任何程式在背景等。

use std::io;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 排程工作的名稱。
pub const NAME: &str = "Typin Updater";

/// 每天在差不多現在的時間執行 `exe check`；那時沒開機就等下次開機後補做。
pub fn create(name: &str, exe: &Path) -> io::Result<()> {
    let file = std::env::temp_dir().join(format!("typin-task-{}.xml", std::process::id()));
    // schtasks 讀的 XML 要是帶 BOM 的 UTF-16。
    let text = Some(0xFEFF)
        .into_iter()
        .chain(definition(exe).encode_utf16().collect::<Vec<_>>());
    std::fs::write(&file, text.flat_map(u16::to_le_bytes).collect::<Vec<u8>>())?;
    let result = schtasks(&[
        "/Create",
        "/F",
        "/TN",
        name,
        "/XML",
        &file.to_string_lossy(),
    ]);
    let _ = std::fs::remove_file(&file);
    result
}

/// 本來就沒有也算成功。
pub fn delete(name: &str) -> io::Result<()> {
    if !exists(name) {
        return Ok(());
    }
    schtasks(&["/Delete", "/F", "/TN", name])
}

pub fn exists(name: &str) -> bool {
    schtasks(&["/Query", "/TN", name]).is_ok()
}

fn schtasks(args: &[&str]) -> io::Result<()> {
    let output = Command::new("schtasks.exe")
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    let message = String::from_utf8_lossy(&output.stderr);
    Err(io::Error::other(format!("schtasks：{}", message.trim())))
}

fn definition(exe: &Path) -> String {
    let exe = exe.to_string_lossy();
    let exe = exe.replace('&', "&amp;").replace('<', "&lt;");
    // 起點是過去的日期，第一次在隔天；RandomDelay 讓大家不會同時下載。
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.3" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>Typin 注音：每天檢查一次新的詞庫與模型。在 Typin 設定的「更新」關掉自動更新，就會移除這個工作。</Description>
  </RegistrationInfo>
  <Triggers>
    <CalendarTrigger>
      <StartBoundary>2026-01-01T12:00:00</StartBoundary>
      <RandomDelay>PT4H</RandomDelay>
      <ScheduleByDay><DaysInterval>1</DaysInterval></ScheduleByDay>
    </CalendarTrigger>
  </Triggers>
  <Principals>
    <Principal id="Author">
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>true</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>true</RunOnlyIfNetworkAvailable>
    <ExecutionTimeLimit>PT1H</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>check</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_is_escaped() {
        let text = definition(Path::new(r"C:\A & B\ime-updater.exe"));
        assert!(text.contains(r"<Command>C:\A &amp; B\ime-updater.exe</Command>"));
    }

    /// 會真的建立一個排程工作，所以平常略過，由 CI 執行。
    #[test]
    #[ignore = "creates a scheduled task"]
    fn a_task_can_be_created_twice_and_deleted_twice() {
        let name = format!("Typin Updater test {}", std::process::id());
        assert!(!exists(&name));
        create(&name, Path::new(r"C:\A & B\ime-updater.exe")).unwrap();
        create(&name, Path::new(r"C:\C\ime-updater.exe")).unwrap();
        assert!(exists(&name));
        delete(&name).unwrap();
        assert!(!exists(&name));
        delete(&name).unwrap();
    }
}
