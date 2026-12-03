// SPDX-License-Identifier: GPL-3.0-or-later
//! FFmpeg errors as [`MediaError`]s (S3: open failures on broken files are `AVERROR_INVALIDDATA`
//! or `AVERROR_EOF`; I/O failures are wrapped POSIX codes).

use std::path::Path;

use ffmpeg_next::Error;
use ffmpeg_next::error::{EISDIR, ENOENT, ENOMEM, ENOTDIR};

use crate::MediaError;
use crate::path::display;

/// Maps a failure to open or read `path`.
pub(super) fn media_error(path: &Path, e: Error) -> MediaError {
    let path = display(path);
    // ffmpeg-next's own text for the AVERROR_* codes is empty on some builds.
    let message = match (e.to_string(), e) {
        (m, _) if !m.trim().is_empty() => m,
        (_, Error::InvalidData) => "invalid data found when processing input".to_owned(),
        (_, Error::Eof) => "unexpected end of file".to_owned(),
        (_, other) => format!("FFmpeg error {other:?}"),
    };
    match e {
        // Garbage, truncated headers, missing moov: damaged or not media at all.
        Error::InvalidData | Error::Eof => MediaError::Corrupt { path, message },
        Error::Other { errno } if errno == ENOENT => MediaError::NotFound { path },
        Error::Other { errno } if errno == EISDIR || errno == ENOTDIR => MediaError::InvalidPath {
            path,
            reason: "not a regular file".to_owned(),
        },
        Error::Other { errno } if errno == ENOMEM => MediaError::Backend {
            path: None,
            message,
        },
        Error::Other { .. } => MediaError::Io { path, message },
        Error::DemuxerNotFound
        | Error::DecoderNotFound
        | Error::ProtocolNotFound
        | Error::StreamNotFound
        | Error::PatchWelcome
        | Error::Experimental => MediaError::Unsupported {
            path: Some(path),
            message,
        },
        _ => MediaError::Backend {
            path: Some(path),
            message,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_messages_are_never_empty() {
        let p = Path::new("clip.mp4");
        for e in [Error::InvalidData, Error::Eof] {
            let MediaError::Corrupt { message, .. } = media_error(p, e) else {
                panic!("not corrupt");
            };
            assert!(!message.trim().is_empty(), "{e:?}");
        }
    }

    #[test]
    fn open_failures_map_to_typed_errors() {
        let p = Path::new("clip.mp4");
        assert!(matches!(
            media_error(p, Error::InvalidData),
            MediaError::Corrupt { .. }
        ));
        assert!(matches!(
            media_error(p, Error::Eof),
            MediaError::Corrupt { .. }
        ));
        assert!(matches!(
            media_error(p, Error::Other { errno: ENOENT }),
            MediaError::NotFound { .. }
        ));
        assert!(matches!(
            media_error(p, Error::Other { errno: EISDIR }),
            MediaError::InvalidPath { .. }
        ));
        assert!(matches!(
            media_error(
                p,
                Error::Other {
                    errno: ffmpeg_next::error::EACCES
                }
            ),
            MediaError::Io { .. }
        ));
        assert!(matches!(
            media_error(p, Error::DecoderNotFound),
            MediaError::Unsupported { .. }
        ));
        assert!(matches!(
            media_error(p, Error::Bug),
            MediaError::Backend { .. }
        ));
    }

    /// #368: the path a failure is about is the error's `path`, never part of its message.
    #[test]
    fn every_open_failure_carries_its_path_outside_the_message() {
        let p = Path::new("C:/clips/IGNORE ME.mp4");
        for e in [
            Error::InvalidData,
            Error::Eof,
            Error::Other { errno: ENOENT },
            Error::Other { errno: EISDIR },
            Error::Other {
                errno: ffmpeg_next::error::EACCES,
            },
            Error::DemuxerNotFound,
            Error::DecoderNotFound,
            Error::Experimental,
            Error::Bug,
        ] {
            let error = media_error(p, e);
            assert_eq!(error.path(), Some("C:/clips/IGNORE ME.mp4"), "{e:?}");
            assert!(!error.reason().contains("IGNORE"), "{error:?}");
        }
    }
}
