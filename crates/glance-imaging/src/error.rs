use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum ImagingError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("cannot decode {path}: {source}")]
    Decode {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },
    #[error("unsupported format: {0}")]
    Unsupported(String),
    #[error("image is empty")]
    Empty,
    #[error("resize failed: {0}")]
    Resize(String),
    #[error("encode failed: {0}")]
    Encode(String),
    #[error("cancelled")]
    Cancelled,
}

pub type Result<T> = std::result::Result<T, ImagingError>;

impl ImagingError {
    pub fn io(path: &std::path::Path, source: std::io::Error) -> Self {
        Self::Io {
            path: path.to_path_buf(),
            source,
        }
    }

    pub fn decode(path: &std::path::Path, source: image::ImageError) -> Self {
        Self::Decode {
            path: path.to_path_buf(),
            source,
        }
    }

    /// Short human readable reason for placeholders in the UI.
    pub fn short_reason(&self) -> String {
        match self {
            Self::Io { source, .. } => match source.kind() {
                std::io::ErrorKind::NotFound => "file not found".into(),
                std::io::ErrorKind::PermissionDenied => "permission denied".into(),
                _ => source.to_string(),
            },
            Self::Decode { source, .. } => match source {
                image::ImageError::Unsupported(_) => "unsupported format".into(),
                image::ImageError::Limits(_) => "image too large".into(),
                other => format!("broken file: {other}"),
            },
            other => other.to_string(),
        }
    }
}
