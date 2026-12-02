use crate::CameraError;
use std::collections::BTreeMap;

pub use camera_media::validate_camera_name;

/// Configure a camera from an explicit `name=device` mapping.
///
/// # Errors
/// Returns a configuration error for an invalid name or specification.
pub fn configure_camera(
    cameras: &mut BTreeMap<String, String>,
    specification: &str,
) -> Result<(), CameraError> {
    let (name, device) = specification.split_once('=').ok_or_else(|| {
        CameraError::Configuration(format!("expected name=device, got {specification:?}"))
    })?;
    validate_camera_name(name)?;
    if device.is_empty() {
        return Err(CameraError::Configuration(format!(
            "empty device for {name}"
        )));
    }
    cameras.insert(name.to_owned(), device.to_owned());
    Ok(())
}
