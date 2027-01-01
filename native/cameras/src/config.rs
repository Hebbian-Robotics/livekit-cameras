use crate::CameraError;
use std::collections::BTreeMap;

use camera_media::CameraName;

/// Configure a camera from an explicit `name=device` mapping.
pub fn configure_camera(
    cameras: &mut BTreeMap<CameraName, String>,
    specification: &str,
) -> Result<(), CameraError> {
    let (name, device) = specification.split_once('=').ok_or_else(|| {
        CameraError::Configuration(format!("expected name=device, got {specification:?}"))
    })?;
    let name = CameraName::try_from(name.to_owned())?;
    if device.is_empty() {
        return Err(CameraError::Configuration(format!(
            "empty device for {name}"
        )));
    }
    cameras.insert(name, device.to_owned());
    Ok(())
}
