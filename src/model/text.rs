use super::{Blob, Exclusions, valid_hash};
use crate::storage::{marker_name, seal};
use anyhow::Result;
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;

// Bound both allocation and worst-case line diff work on the sync thread.
const MAX_BYTES: u64 = 256 * 1024;
const MAX_LINES: usize = 4096;

pub fn eligible(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ["md", "markdown", "txt"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    })
}

// Check UTF-8 and the original object while normalizing only CRLF. Keep
// memory bounded even for a binary object with no newline in its first MiB.
fn text_digest(objects: &Path, blob: &Blob) -> Option<blake3::Hash> {
    if !valid_hash(&blob.hash) || blob.size > crate::storage::MAX_SIZE {
        return None;
    }
    let mut file = File::open(objects.join(&blob.hash))
        .ok()?
        .take(blob.size + 1);
    let mut original = blake3::Hasher::new();
    let mut normalized = blake3::Hasher::new();
    let mut buffer = [0; 32768];
    let mut carry = 0;
    loop {
        let n = file.read(&mut buffer[carry..]).ok()?;
        original.update(&buffer[carry..carry + n]);
        let bytes = &buffer[..carry + n];
        if bytes.contains(&0) {
            return None;
        }
        // A chunk may end in the middle of a character or a CRLF pair.
        let text = match std::str::from_utf8(bytes) {
            Ok(text) if n == 0 => text,
            Ok(text) => text.strip_suffix('\r').unwrap_or(text),
            Err(e) if n > 0 && e.error_len().is_none() => {
                std::str::from_utf8(&bytes[..e.valid_up_to()]).ok()?
            }
            Err(_) => return None,
        };
        normalized.update(text.replace("\r\n", "\n").as_bytes());
        if n == 0 {
            break;
        }
        let used = text.len();
        carry = bytes.len() - used;
        buffer.copy_within(used..used + carry, 0);
    }
    (original.count() == blob.size && original.finalize().to_hex().as_str() == blob.hash)
        .then(|| normalized.finalize())
}

pub fn equivalent(objects: &Path, a: Option<&Blob>, b: Option<&Blob>) -> bool {
    if a == b {
        return true;
    }
    let (Some(a), Some(b)) = (a, b) else {
        return false;
    };
    a.executable == b.executable
        && a.size.max(b.size) <= a.size.min(b.size).saturating_mul(2)
        && text_digest(objects, a).is_some_and(|hash| text_digest(objects, b) == Some(hash))
}

pub fn read(objects: &Path, blob: &Blob) -> Option<String> {
    if blob.size > MAX_BYTES || !valid_hash(&blob.hash) {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(objects.join(&blob.hash))
        .ok()?
        .take(blob.size + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 != blob.size
        || bytes.contains(&0)
        || blake3::hash(&bytes).to_hex().as_str() != blob.hash
    {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    (text.lines().count() <= MAX_LINES).then_some(text)
}

// Treat skill metadata as one unit. Never synthesize a header by mixing
// independent edits to different keys, or guess where an unclosed header ends.
fn frontmatter(text: &str) -> Option<&str> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.split_inclusive('\n');
    if lines.next().is_none_or(|line| line.trim_end() != "---") {
        return Some("");
    }
    let mut end = text.find('\n')? + 1;
    for line in lines {
        end += line.len();
        if matches!(line.trim_end(), "---" | "...") {
            return Some(&text[..end]);
        }
    }
    None
}

fn metadata_preserved(base: &str, a: &str, b: &str, merged: &str) -> bool {
    let [Some(base), Some(a), Some(b), Some(result)] = [base, a, b, merged].map(frontmatter) else {
        return false;
    };
    (a == b && result == a) || (a == base && result == b) || (b == base && result == a)
}

pub(super) fn combine(
    objects: &Path,
    path: &str,
    base: &Blob,
    a: &Blob,
    b: &Blob,
    excluded: &Exclusions,
) -> Result<Option<Blob>> {
    if !eligible(path) || [base, a, b].iter().any(|blob| blob.executable) {
        return Ok(None);
    }
    // Peers must call the diff algorithm with the same argument order.
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    let (Some(base), Some(left), Some(right)) =
        (read(objects, base), read(objects, a), read(objects, b))
    else {
        return Ok(None);
    };
    // An older client may still advertise a line-ending conversion as an edit.
    let normalized = base.replace("\r\n", "\n");
    let merged = if left.replace("\r\n", "\n") == normalized {
        right.clone()
    } else if right.replace("\r\n", "\n") == normalized {
        left.clone()
    } else if let Ok(merged) = diffy::merge(&base, &left, &right) {
        merged
    } else {
        // Never install conflict markers as instructions.
        return Ok(None);
    };
    if merged.len() as u64 > MAX_BYTES || merged.lines().count() > MAX_LINES {
        return Ok(None);
    }
    if let Some(name) = marker_name(path)
        && ((merged != left
            && merged != right
            && !metadata_preserved(&base, &left, &right, &merged))
            || (excluded.checks_body(name) && excluded.body_match(merged.as_bytes())?.is_some()))
    {
        return Ok(None);
    }
    let blob = Blob {
        hash: blake3::hash(merged.as_bytes()).to_hex().to_string(),
        size: merged.len() as u64,
        executable: false,
    };
    if !objects.join(&blob.hash).try_exists()? {
        let mut file = NamedTempFile::new_in(objects)?;
        file.write_all(merged.as_bytes())?;
        seal(file, objects, &blob, &blob.hash)?;
    }
    Ok(Some(blob))
}
