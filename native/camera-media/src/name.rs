use crate::MediaError;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct CameraName(String);

impl TryFrom<String> for CameraName {
    type Error = MediaError;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        validate_camera_name(&name)?;
        Ok(Self(name))
    }
}

impl CameraName {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for CameraName {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl std::borrow::Borrow<str> for CameraName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

/// Camera participant names use 1–40 lowercase ASCII letters, digits, underscores.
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
    use super::CameraName;

    #[test]
    fn camera_names_are_safe_and_bounded() {
        for name in ["a", "front_2", "a".repeat(40).as_str()] {
            assert!(CameraName::try_from(name.to_owned()).is_ok());
        }
        for name in ["", "UPPER", "../outside", "café", "a".repeat(41).as_str()] {
            assert!(CameraName::try_from(name.to_owned()).is_err());
        }
    }
}
