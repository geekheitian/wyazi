use std::io;
use std::path::{Path, PathBuf};

use crate::archive;
use crate::fs_util::{self, Entry};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum VfsLocation {
    Local(PathBuf),
    Archive {
        archive: PathBuf,
        /// `""` at the archive root, otherwise slash-separated without
        /// leading or trailing `/`.
        inner: String,
    },
}

impl VfsLocation {
    pub fn is_archive(&self) -> bool {
        matches!(self, VfsLocation::Archive { .. })
    }

    pub fn local_dir(&self) -> Option<&Path> {
        match self {
            VfsLocation::Local(path) => Some(path),
            VfsLocation::Archive { .. } => None,
        }
    }

    pub fn archive_path(&self) -> Option<&Path> {
        match self {
            VfsLocation::Local(_) => None,
            VfsLocation::Archive { archive, .. } => Some(archive),
        }
    }

    pub fn fallback_local_dir(&self) -> PathBuf {
        match self {
            VfsLocation::Local(path) => path.clone(),
            VfsLocation::Archive { archive, .. } => archive
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
        }
    }

    pub fn parent(&self) -> Option<VfsLocation> {
        match self {
            VfsLocation::Local(path) => path
                .parent()
                .map(|parent| VfsLocation::Local(parent.to_path_buf())),
            VfsLocation::Archive { archive, inner } => {
                if inner.is_empty() {
                    return archive.parent().map(|parent| {
                        VfsLocation::Local(parent.to_path_buf())
                    });
                }
                let parent_inner = match inner.rfind('/') {
                    Some(index) => inner[..index].to_owned(),
                    None => String::new(),
                };
                Some(VfsLocation::Archive {
                    archive: archive.clone(),
                    inner: parent_inner,
                })
            }
        }
    }

    pub fn title(&self) -> String {
        match self {
            VfsLocation::Local(path) => path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string()),
            VfsLocation::Archive { archive, inner } => {
                if let Some(last) = inner.rsplit('/').next().filter(|s| !s.is_empty()) {
                    return last.to_owned();
                }
                archive
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| archive.display().to_string())
            }
        }
    }

    pub fn display_path(&self) -> String {
        match self {
            VfsLocation::Local(path) => path.display().to_string(),
            VfsLocation::Archive { archive, inner } => {
                if inner.is_empty() {
                    archive.display().to_string()
                } else {
                    format!("{}/{}", archive.display(), inner)
                }
            }
        }
    }
}

pub fn list_dir(
    location: &VfsLocation,
    show_hidden: bool,
    sort: crate::sort::Sort,
) -> io::Result<Vec<Entry>> {
    match location {
        VfsLocation::Local(path) => fs_util::read_dir(path, show_hidden, sort),
        VfsLocation::Archive { archive, inner } => {
            archive::list_sorted(archive, inner, show_hidden, sort)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_location_helpers() {
        let loc = VfsLocation::Local(PathBuf::from("/tmp/work"));
        assert!(!loc.is_archive());
        assert_eq!(loc.local_dir(), Some(Path::new("/tmp/work")));
        assert_eq!(loc.archive_path(), None);
        assert_eq!(loc.fallback_local_dir(), PathBuf::from("/tmp/work"));
        assert_eq!(
            loc.parent(),
            Some(VfsLocation::Local(PathBuf::from("/tmp")))
        );
        assert_eq!(loc.title(), "work");
        assert_eq!(loc.display_path(), "/tmp/work");
    }

    #[test]
    fn archive_parent_walks_inner_segments_then_exits_to_local() {
        let root = VfsLocation::Archive {
            archive: PathBuf::from("/tmp/a.zip"),
            inner: String::new(),
        };
        assert!(root.is_archive());
        assert_eq!(root.local_dir(), None);
        assert_eq!(root.archive_path(), Some(Path::new("/tmp/a.zip")));
        assert_eq!(root.fallback_local_dir(), PathBuf::from("/tmp"));
        assert_eq!(
            root.parent(),
            Some(VfsLocation::Local(PathBuf::from("/tmp")))
        );
        assert_eq!(root.title(), "a.zip");

        let nested = VfsLocation::Archive {
            archive: PathBuf::from("/tmp/a.zip"),
            inner: "a/b".to_owned(),
        };
        assert_eq!(
            nested.parent(),
            Some(VfsLocation::Archive {
                archive: PathBuf::from("/tmp/a.zip"),
                inner: "a".to_owned(),
            })
        );
        assert_eq!(nested.title(), "b");
        assert_eq!(nested.display_path(), "/tmp/a.zip/a/b");

        let single = VfsLocation::Archive {
            archive: PathBuf::from("/tmp/a.zip"),
            inner: "a".to_owned(),
        };
        assert_eq!(
            single.parent(),
            Some(VfsLocation::Archive {
                archive: PathBuf::from("/tmp/a.zip"),
                inner: String::new(),
            })
        );
    }
}
