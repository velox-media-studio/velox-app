use velox_protocol::{path_segments, ProtocolError};

/// Maps root-relative backend paths onto paths inside the configured share.
#[derive(Debug, Clone)]
pub(crate) struct PathMapper {
    root: String,
}

impl PathMapper {
    pub(crate) fn new(root: &str) -> Result<Self, ProtocolError> {
        let segments = path_segments(root)?;
        Ok(Self {
            root: segments.join("/"),
        })
    }

    pub(crate) fn resolve(&self, path: &str) -> Result<String, ProtocolError> {
        let segments = path_segments(path)?;
        if self.root.is_empty() {
            return Ok(segments.join("/"));
        }
        if segments.is_empty() {
            return Ok(self.root.clone());
        }
        Ok(format!("{}/{}", self.root, segments.join("/")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use velox_protocol::ErrorCategory;

    #[test]
    fn joins_root_and_relative_paths() {
        let mapper = PathMapper::new("videos/中文").unwrap();
        assert_eq!(mapper.resolve("").unwrap(), "videos/中文");
        assert_eq!(mapper.resolve("a/b.mkv").unwrap(), "videos/中文/a/b.mkv");
        assert_eq!(
            mapper.resolve("cafe\u{301}/😀 #%?.txt").unwrap(),
            "videos/中文/cafe\u{301}/😀 #%?.txt"
        );

        let root = PathMapper::new("").unwrap();
        assert_eq!(root.resolve("").unwrap(), "");
        assert_eq!(root.resolve("a/b").unwrap(), "a/b");
    }

    #[test]
    fn rejects_parent_and_invalid_segments() {
        let mapper = PathMapper::new("root").unwrap();
        for bad in ["..", "../x", "a/../b", "a//b", "./a", "/a", "a/", "a\\b"] {
            let err = mapper.resolve(bad).unwrap_err();
            assert_eq!(
                err.category(),
                ErrorCategory::InvalidResponse,
                "input {bad:?}"
            );
            assert!(matches!(err, ProtocolError::InvalidPath(_)));
        }
        assert!(PathMapper::new("../root").is_err());
        assert!(PathMapper::new("/abs").is_err());
        assert!(PathMapper::new("a\\b").is_err());
        assert!(PathMapper::new("a\0b").is_err());
    }
}
