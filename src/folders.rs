use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

use crate::{runtime::Layout, storage::check_root};

pub struct Folders {
    pub candidates: Vec<PathBuf>,
    pub selected: Vec<PathBuf>,
}

impl Folders {
    pub fn new(layout: &Layout, selected: &[PathBuf]) -> Result<Self> {
        let mut candidates = layout.candidates()?;
        for path in selected {
            if !candidates.contains(path) {
                candidates.push(path.clone());
            }
        }
        Ok(Self {
            candidates,
            selected: selected.to_vec(),
        })
    }

    pub fn toggle(&mut self, index: usize) {
        let path = &self.candidates[index];
        if self.selected.contains(path) {
            self.selected.retain(|p| p != path);
        } else {
            self.selected.push(path.clone());
        }
    }

    pub fn add(&mut self, path: PathBuf) -> Result<()> {
        check_root(&path)?;
        ensure!(
            path.is_absolute() && path.is_dir(),
            "存在するフォルダの絶対パスを指定してください"
        );
        check_root(&path.canonicalize()?)?;
        ensure!(
            !path.join("SKILL.md").try_exists()?,
            "スキルを格納する親フォルダを選択してください"
        );
        if !self.candidates.contains(&path) {
            self.candidates.push(path.clone());
        }
        if !self.selected.contains(&path) {
            self.selected.push(path);
        }
        Ok(())
    }

    pub fn checked(&self, data: &Path) -> Result<Vec<PathBuf>> {
        ensure!(!self.selected.is_empty(), "同期先を 1 つ以上選んでください");
        let data = data.canonicalize()?;
        let mut seen: Vec<PathBuf> = Vec::new();
        for path in &self.selected {
            check_root(path)?;
            let root = if path.try_exists()? {
                path.canonicalize()?
            } else {
                path.to_owned()
            };
            check_root(&root)?;
            ensure!(
                !root.starts_with(&data) && !data.starts_with(&root),
                "アプリの保存先と重なるフォルダは選択できません"
            );
            ensure!(
                !seen
                    .iter()
                    .any(|p| *p != root && (p.starts_with(&root) || root.starts_with(p))),
                "同期フォルダ同士を入れ子にできません"
            );
            seen.push(root);
        }
        Ok(self.selected.clone())
    }
}

pub fn display(home: &Path, path: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(relative) => format!("~/{}", relative.to_string_lossy().replace('\\', "/")),
        Err(_) => path.display().to_string(),
    }
}
