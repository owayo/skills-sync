use super::{Blob, Exclusions, valid_hash};
use crate::storage::{marker_name, seal};
use anyhow::Result;
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};
use tempfile::NamedTempFile;

// 同期処理で使うメモリと行単位の差分計算量に上限を設ける。
const MAX_BYTES: u64 = 256 * 1024;
const MAX_LINES: usize = 4096;

pub fn eligible(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, ext)| {
        ["md", "markdown", "txt"]
            .iter()
            .any(|e| ext.eq_ignore_ascii_case(e))
    })
}

#[cfg(test)]
thread_local! {
    pub(crate) static DIGEST_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// CRLF だけを正規化しながら UTF-8 と元の内容を検証する。
// 改行のない大きなバイナリでもメモリ使用量を一定範囲に収める。
fn text_digest(objects: &Path, blob: &Blob) -> Option<blake3::Hash> {
    if !valid_hash(&blob.hash) || blob.size > crate::storage::MAX_SIZE {
        return None;
    }
    let mut file = File::open(objects.join(&blob.hash))
        .ok()?
        .take(blob.size + 1);
    #[cfg(test)]
    DIGEST_READS.set(DIGEST_READS.get() + 1);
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
        // 読み込みの境界が文字や CRLF の途中に来ることがある。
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

// 編集の検出、台帳の統合、履歴の確認、反映の間で検証済みの結果を共有する。
// 読めなかった版は記録しない。次の照合では改めてファイルを検証する。
#[derive(Default)]
pub struct Digests(std::collections::BTreeMap<Blob, blake3::Hash>);

impl Digests {
    fn digest(&mut self, objects: &Path, blob: &Blob) -> Option<blake3::Hash> {
        if let Some(hash) = self.0.get(blob) {
            return Some(*hash);
        }
        let hash = text_digest(objects, blob)?;
        self.0.insert(blob.clone(), hash);
        Some(hash)
    }

    pub fn equivalent(&mut self, objects: &Path, a: Option<&Blob>, b: Option<&Blob>) -> bool {
        equivalent_with(a, b, |blob| self.digest(objects, blob))
    }

    pub fn equivalent_to<'a>(
        &'a mut self,
        objects: &'a Path,
        target: &'a Blob,
    ) -> impl FnMut(&Blob) -> bool + 'a {
        // テキストとして読めない新版も、この履歴検索の間だけ判定を再利用する。
        let mut checked = None;
        move |other| {
            equivalent_with(Some(target), Some(other), |blob| {
                if blob == target {
                    *checked.get_or_insert_with(|| self.digest(objects, target))
                } else {
                    self.digest(objects, blob)
                }
            })
        }
    }
}

pub fn equivalent(objects: &Path, a: Option<&Blob>, b: Option<&Blob>) -> bool {
    equivalent_with(a, b, |blob| text_digest(objects, blob))
}

fn equivalent_with(
    a: Option<&Blob>,
    b: Option<&Blob>,
    mut digest: impl FnMut(&Blob) -> Option<blake3::Hash>,
) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => {
            a == b
                || (a.executable == b.executable
                    && a.size.max(b.size) <= a.size.min(b.size).saturating_mul(2)
                    && digest(a).is_some_and(|hash| digest(b) == Some(hash)))
        }
        (None, None) => true,
        _ => false,
    }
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

// メタデータはひとまとまりで扱う。別々のキーへの編集を混ぜたり、
// 閉じていないヘッダーの終端を推測したりしない。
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
    // 各端末で同じ順序で差分計算に入力する。
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    let (Some(base), Some(left), Some(right)) =
        (read(objects, base), read(objects, a), read(objects, b))
    else {
        return Ok(None);
    };
    let [base_lf, left_lf, right_lf] =
        [&base, &left, &right].map(|text| text.replace("\r\n", "\n"));
    let marker = marker_name(path);
    // 旧版の端末は改行コードだけの変更も編集として送ることがある。
    let merged = if left_lf == base_lf {
        right
    } else if right_lf == base_lf {
        left
    } else {
        // 改行の違いで行全体やメタデータが変更されたと判定しない。
        let Ok(merged) = diffy::merge(&base_lf, &left_lf, &right_lf) else {
            // 競合マーカーをスキルの指示として書き込まない。
            return Ok(None);
        };
        if marker.is_some()
            && merged != left_lf
            && merged != right_lf
            && !metadata_preserved(&base_lf, &left_lf, &right_lf, &merged)
        {
            return Ok(None);
        }
        // 3 版がすべて CRLF なら元に戻す。混在時はどちらの端末でも LF に揃える。
        if [&base, &left, &right].iter().all(|text| {
            text.match_indices('\n')
                .all(|(i, _)| text[..i].ends_with('\r'))
        }) {
            merged.replace('\n', "\r\n")
        } else {
            merged
        }
    };
    if merged.len() as u64 > MAX_BYTES || merged.lines().count() > MAX_LINES {
        return Ok(None);
    }
    if let Some((name, _)) = path.split_once('/')
        && (marker.is_some() || excluded.exclude_invisible)
        && excluded.checks_body(name)
        && excluded
            .file_match(path, std::io::Cursor::new(merged.as_bytes()))?
            .is_some()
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
        drop(seal(file, objects, &blob, &blob.hash)?);
    }
    Ok(Some(blob))
}
