//! 连接令牌：首次启动时随机生成，之后一直沿用。

use std::{
    fs,
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
};

pub fn load_or_create(path: &Path) -> io::Result<String> {
    if let Ok(token) = fs::read_to_string(path) {
        let token = token.trim();
        if token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(token.to_owned());
        }
    }
    let token = random()?;
    let mut file = fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    file.write_all(token.as_bytes())?;
    Ok(token)
}

/// 64 位十六进制数字。
pub fn random() -> io::Result<String> {
    let mut random = [0; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    Ok(random.iter().map(|b| format!("{b:02x}")).collect())
}

/// 耗时与内容无关，不让人靠响应时间逐位猜出令牌。
pub fn matches(expected: &str, given: &str) -> bool {
    expected.len() == given.len()
        && expected.bytes().zip(given.bytes()).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_kept_and_damaged_one_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token");
        let token = load_or_create(&path).unwrap();
        assert_eq!(token.len(), 64);
        assert_eq!(load_or_create(&path).unwrap(), token);
        fs::write(&path, "").unwrap();
        assert_ne!(load_or_create(&path).unwrap(), token);
    }

    #[test]
    fn only_the_exact_token_matches() {
        assert!(matches("abcd", "abcd"));
        for wrong in ["", "abc", "abce", "abcde"] {
            assert!(!matches("abcd", wrong));
        }
    }
}
