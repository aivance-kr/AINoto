//! 게시판이 만든 백업 ZIP 을 찾고 다른 곳에 복사한다. 만들기와 정리는 게시판이 한다.

use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("storage").join("backups")
}

/// 가장 최근 백업. 이름에 만든 시각이 있어 이름순이 시간순이다. 만드는 중인 것은 `.zip.part` 라 빠진다.
pub fn latest(data_dir: &Path) -> Option<PathBuf> {
    let files = std::fs::read_dir(dir(data_dir)).ok()?.flatten();
    files
        .filter(|f| {
            let name = f.file_name();
            let name = name.to_string_lossy();
            name.starts_with("ainoto-backup-") && name.ends_with(".zip")
        })
        .max_by_key(|f| f.file_name())
        .map(|f| f.path())
}

/// 옆에 다 쓴 뒤 이름을 바꾼다. 도중에 USB 를 뽑아도 반쪽짜리가 백업으로 보이지 않는다.
pub fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
    if to
        .canonicalize()
        .is_ok_and(|to| from.canonicalize().is_ok_and(|from| from == to))
    {
        return Err(std::io::Error::other("원본과 같은 파일입니다"));
    }
    let mut part = OsString::from(to);
    part.push(".part");
    let part = PathBuf::from(part);
    let copied = write(from, &part).and_then(|()| std::fs::rename(&part, to));
    if copied.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    copied
}

fn write(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut out = File::create(to)?;
    std::io::copy(&mut File::open(from)?, &mut out)?;
    out.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_is_the_newest_finished_backup() {
        let data = tempfile::tempdir().unwrap();
        assert_eq!(latest(data.path()), None);
        let dir = dir(data.path());
        std::fs::create_dir_all(&dir).unwrap();
        for name in [
            "ainoto-backup-20261230-235959-ffffffff.zip",
            "ainoto-backup-20261231-000000-00000000.zip",
            "ainoto-backup-20261231-010000-00000000.zip.part",
            "zzz.zip",
        ] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let expected = dir.join("ainoto-backup-20261231-000000-00000000.zip");
        assert_eq!(latest(data.path()), Some(expected));
    }

    #[test]
    fn copy_replaces_the_target_but_never_the_original() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("원 본.zip"), dir.path().join("사 본.zip"));
        std::fs::write(&from, "new").unwrap();
        std::fs::write(&to, "older").unwrap();
        copy(&from, &to).unwrap();
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        assert!(copy(&from, &from).is_err());
        assert_eq!(std::fs::read_to_string(&from).unwrap(), "new");
        assert!(copy(&dir.path().join("없음"), &to).is_err());
        assert_eq!(std::fs::read_to_string(&to).unwrap(), "new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }
}
