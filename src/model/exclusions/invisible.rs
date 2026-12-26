use std::io::{self, Read};

// Unicode 17.0 DerivedCoreProperties.txt の Default_Ignorable_Code_Point。
// 空白・タブ・改行、濁点など通常の結合文字を含めない。
fn invisible(c: char) -> bool {
    matches!(c as u32,
        0xad | 0x34f | 0x61c | 0x115f..=0x1160 | 0x17b4..=0x17b5 |
        0x180b..=0x180f | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f |
        0x3164 | 0xfe00..=0xfe0f | 0xfeff | 0xffa0 | 0xfff0..=0xfff8 |
        0x1bca0..=0x1bca3 | 0x1d173..=0x1d17a | 0xe0000..=0xe0fff
    )
}

pub(super) fn in_name(name: &str) -> bool {
    name.chars().any(invisible)
}

// ファイル先頭の UTF-8 BOM は符号化の目印として一つだけ許す。
// 補助ファイルは UTF-8 テキストだけを対象にし、画像等の偶然のバイト列を除く。
// SKILL.md は不正なバイトがあっても、その前後の文字を検査する。
pub(super) fn in_file(mut input: impl Read, marker: bool) -> io::Result<bool> {
    let mut buf = [0; 32768];
    let mut left = 0;
    let mut first = true;
    let mut found = false;
    loop {
        let n = input.read(&mut buf[left..])?;
        let end = left + n;
        let mut bytes = &buf[..end];
        if !marker && bytes.contains(&0) {
            return Ok(false);
        }
        while !bytes.is_empty() {
            let (text, bad) = match std::str::from_utf8(bytes) {
                Ok(text) => (text, Some(0)),
                Err(e) => (
                    std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap(),
                    e.error_len(),
                ),
            };
            let check = if first {
                text.strip_prefix('\u{feff}').unwrap_or(text)
            } else {
                text
            };
            found |= in_name(check);
            if found && marker {
                return Ok(true);
            }
            bytes = &bytes[text.len()..];
            first &= text.is_empty();
            let Some(skip) = bad else { break };
            if skip != 0 {
                if !marker {
                    return Ok(false);
                }
                first = false;
                bytes = &bytes[skip..];
            }
        }
        left = bytes.len();
        if n == 0 {
            return Ok(found && (marker || left == 0));
        }
        buf.copy_within(end - left..end, 0);
    }
}
