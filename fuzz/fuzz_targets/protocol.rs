#![no_main]

use ime_fuzz_targets as _;

libfuzzer_sys::fuzz_target!(
    init: ime_fuzz::save_input_on_panic(),
    |data: &[u8]| ime_fuzz::protocol(data)
);
