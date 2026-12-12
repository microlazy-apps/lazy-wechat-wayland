//! 窗口外观：网页上改，存在这里，再推给正在显示的 maypipe。内容由 maypipe 检查，这里不关心。

use std::{fs, path::PathBuf};

use serde_json::Value;
use tokio::sync::watch;

const MAX_SIZE: usize = 4096;

pub struct Settings {
    path: PathBuf,
    /// 用户还没改过时没有，由 Mac 上的配置文件决定。
    current: watch::Sender<Option<String>>,
}

impl Settings {
    pub fn load(path: PathBuf) -> Self {
        let saved = fs::read_to_string(&path).ok().and_then(|text| normalize(&text));
        Self { path, current: watch::Sender::new(saved) }
    }

    pub fn current(&self) -> Option<String> {
        self.current.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<Option<String>> {
        self.current.subscribe()
    }

    pub fn change(&self, text: &str) -> Result<(), String> {
        let new = normalize(text).ok_or("设置的格式不对")?;
        let staging = self.path.with_extension("new");
        fs::write(&staging, &new)
            .and_then(|()| fs::rename(&staging, &self.path))
            .map_err(|err| format!("保存设置失败: {err}"))?;
        self.current.send_replace(Some(new));
        Ok(())
    }
}

fn normalize(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    (text.len() <= MAX_SIZE && value.is_object()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_are_saved_and_pushed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let settings = Settings::load(path.clone());
        assert_eq!(settings.current(), None);
        let mut pushed = settings.subscribe();
        settings.change(r#"{ "border": {} }"#).unwrap();
        assert!(pushed.has_changed().unwrap());
        assert_eq!(pushed.borrow_and_update().as_deref(), Some(r#"{"border":{}}"#));
        for wrong in ["", "[]", "null", &format!("{{\"a\":\"{}\"}}", "x".repeat(MAX_SIZE))] {
            assert!(settings.change(wrong).is_err());
        }
        assert_eq!(Settings::load(path).current().as_deref(), Some(r#"{"border":{}}"#));
    }
}
