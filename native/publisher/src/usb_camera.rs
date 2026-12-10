//! Resolve USB cameras by vendor, product and serial number.
use std::{io, str::FromStr};

use crate::config::CameraDevice;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsbCameraIdentity {
    vendor: u16,
    product: u16,
    serial: String,
}

impl FromStr for UsbCameraIdentity {
    type Err = io::Error;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "Expected VID:PID:USB_SERIAL");
        let mut fields = input.splitn(3, ':');
        let vendor = parse_hex(fields.next().ok_or_else(invalid)?).ok_or_else(invalid)?;
        let product = parse_hex(fields.next().ok_or_else(invalid)?).ok_or_else(invalid)?;
        let serial = fields
            .next()
            .filter(|value| !value.is_empty())
            .ok_or_else(invalid)?;
        Ok(Self {
            vendor,
            product,
            serial: serial.to_owned(),
        })
    }
}

fn parse_hex(value: &str) -> Option<u16> {
    u16::from_str_radix(value.strip_prefix("0x").unwrap_or(value), 16).ok()
}

#[derive(Debug, PartialEq, Eq)]
pub enum UsbMatch<Device> {
    Unique(Device),
    Disconnected,
    Ambiguous,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn find_usb_device(identity: &UsbCameraIdentity) -> io::Result<UsbMatch<nusb::DeviceInfo>> {
    use nusb::MaybeFuture;

    let devices = nusb::list_devices().wait()?;
    Ok(unique_device(devices.filter(|device| {
        device.vendor_id() == identity.vendor
            && device.product_id() == identity.product
            && device.serial_number() == Some(identity.serial.as_str())
    })))
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn unique_device<Device>(mut matching_devices: impl Iterator<Item = Device>) -> UsbMatch<Device> {
    let Some(first) = matching_devices.next() else {
        return UsbMatch::Disconnected;
    };
    if matching_devices.next().is_some() {
        UsbMatch::Ambiguous
    } else {
        UsbMatch::Unique(first)
    }
}

#[cfg(target_os = "linux")]
pub fn resolve(identity: &UsbCameraIdentity) -> io::Result<UsbMatch<CameraDevice>> {
    use std::fs;
    use v4l::capability::Flags;

    let physical = match find_usb_device(identity)? {
        UsbMatch::Unique(device) => device,
        UsbMatch::Disconnected => return Ok(UsbMatch::Disconnected),
        UsbMatch::Ambiguous => return Ok(UsbMatch::Ambiguous),
    };
    let devices = fs::read_dir("/sys/class/video4linux")?;
    let index = devices
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let parent = fs::canonicalize(entry.path().join("device")).ok()?;
            linux_capture_index(entry.file_name().to_str()?, &parent, physical.sysfs_path())
        })
        .filter(|index| {
            v4l::Device::new(*index)
                .and_then(|device| device.query_caps())
                .is_ok_and(|caps| caps.capabilities.contains(Flags::VIDEO_CAPTURE))
        })
        .min()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Matching USB camera has no accessible video capture device",
            )
        })?;

    // WHY: Numeric selectors stop on capture loss. The publisher can then resolve USB identity again.
    Ok(UsbMatch::Unique(CameraDevice::Selector(index.to_string())))
}

#[cfg(any(target_os = "linux", test))]
fn linux_capture_index(
    node_name: &str,
    resolved_parent: &std::path::Path,
    usb_device: &std::path::Path,
) -> Option<usize> {
    if !resolved_parent.starts_with(usb_device) {
        return None;
    }
    node_name.strip_prefix("video")?.parse().ok()
}

#[cfg(target_os = "macos")]
pub fn resolve(identity: &UsbCameraIdentity) -> io::Result<UsbMatch<CameraDevice>> {
    let usb_device = match find_usb_device(identity)? {
        UsbMatch::Unique(device) => device,
        UsbMatch::Disconnected => return Ok(UsbMatch::Disconnected),
        UsbMatch::Ambiguous => return Ok(UsbMatch::Ambiguous),
    };
    Ok(UsbMatch::Unique(CameraDevice::AvFoundationId(
        avfoundation_id(identity, usb_device.location_id()),
    )))
}

#[cfg(any(target_os = "macos", test))]
fn avfoundation_id(identity: &UsbCameraIdentity, location: u32) -> u64 {
    // WHY: The capture subprocess matches the port, vendor and product against its fresh inventory.
    (u64::from(location) << 32) | (u64::from(identity.vendor) << 16) | u64::from(identity.product)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn resolve(_identity: &UsbCameraIdentity) -> io::Result<UsbMatch<CameraDevice>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "USB camera matching is unavailable on this platform",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_selection_requires_exactly_one_physical_match() {
        assert_eq!(
            unique_device(["wrist"].into_iter()),
            UsbMatch::Unique("wrist")
        );
        assert_eq!(
            unique_device(std::iter::empty::<&str>()),
            UsbMatch::Disconnected
        );
        assert_eq!(
            unique_device(["wrist", "second wrist"].into_iter()),
            UsbMatch::Ambiguous
        );
    }

    #[test]
    fn mac_capture_id_follows_the_selected_usb_port() -> io::Result<()> {
        let identity: UsbCameraIdentity = "1234:abcd:TEAM_CAMERA".parse()?;
        assert_eq!(
            avfoundation_id(&identity, 0x1460_0000),
            0x1460_0000_1234_abcd
        );
        assert_eq!(
            avfoundation_id(&identity, 0x1470_0000),
            0x1470_0000_1234_abcd
        );
        Ok(())
    }

    #[test]
    fn linux_capture_nodes_follow_the_matching_usb_parent() {
        use std::path::Path;

        let usb_device = Path::new("/sys/devices/wrist");
        for (node, parent, expected) in [
            ("video2", "/sys/devices/wrist/interface", Some(2)),
            ("video3", "/sys/devices/wrist/interface", Some(3)),
            ("video0", "/sys/devices/wrist-other/interface", None),
            ("media0", "/sys/devices/wrist/interface", None),
        ] {
            assert_eq!(
                linux_capture_index(node, Path::new(parent), usb_device),
                expected
            );
        }
    }
}
