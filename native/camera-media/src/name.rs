use crate::MediaError;

/// Camera participant names use 1–40 lowercase ASCII letters, digits, underscores.
///
/// # Errors
/// Returns `InvalidCameraName` for an invalid name.
pub fn validate_camera_name(name: &str) -> Result<(), MediaError> {
    if name.is_empty()
        || name.len() > 40
        || !name.bytes().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == b'_'
        })
    {
        return Err(MediaError::InvalidCameraName(name.to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::validate_camera_name;

    #[test]
    fn camera_names_are_safe_and_bounded() {
        for name in ["a", "front_2", "a".repeat(40).as_str()] {
            assert!(validate_camera_name(name).is_ok());
        }
        for name in ["", "UPPER", "../outside", "café", "a".repeat(41).as_str()] {
            assert!(validate_camera_name(name).is_err());
        }
    }
}
