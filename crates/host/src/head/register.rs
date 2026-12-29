//! The device list as `devices.set` last sent it. The stream library's
//! client manager pairs exactly these certificates; the rights come from
//! here. Nothing is written to disk: the service sends the list at every
//! head start.

use std::collections::HashSet;
use std::sync::{PoisonError, RwLock};

use moonshine::clients::{ClientManager, cert_pem_fingerprint};
use podstage_proto::host::HeadDevice;

pub struct Register {
    clients: ClientManager,
    devices: RwLock<Vec<HeadDevice>>,
}

impl Register {
    /// An empty register over `clients`, a manager whose paired
    /// certificates come from outside.
    pub fn new(clients: ClientManager) -> Register {
        Register {
            clients,
            devices: RwLock::new(Vec::new()),
        }
    }

    pub fn clients(&self) -> &ClientManager {
        &self.clients
    }

    /// Replaces the whole list. Refuses one with a device whose
    /// `cert_sha256` is not its certificate's, or a certificate or device id
    /// listed twice, and keeps the old list then: a wrong fingerprint would
    /// pair one certificate under the rights of another.
    pub fn set(&self, devices: Vec<HeadDevice>) -> Result<(), String> {
        let (mut certs, mut ids) = (HashSet::new(), HashSet::new());
        for device in &devices {
            match cert_pem_fingerprint(&device.cert) {
                Some(sha) if sha == device.cert_sha256 => {}
                Some(_) => {
                    return Err(format!(
                        "device {}: cert_sha256 is not its certificate's",
                        device.id
                    ));
                }
                None => return Err(format!("device {}: no PEM certificate", device.id)),
            }
            if !certs.insert(device.cert_sha256.as_str()) {
                return Err(format!("device {}: certificate listed twice", device.id));
            }
            if !ids.insert(&device.id) {
                return Err(format!("device {} is listed twice", device.id));
            }
        }
        // Both under the write lock: a launch reads the rights after the
        // stream library checked the pairing, so the two change together.
        let mut held = self.devices.write().unwrap_or_else(PoisonError::into_inner);
        self.clients
            .set_paired(devices.iter().map(|d| d.cert_sha256.clone()))
            .map_err(|()| "the paired certificates did not change".to_owned())?;
        *held = devices;
        Ok(())
    }

    /// Whether `device` (a `cert_sha256`) is listed and may open `app_id`.
    pub fn allows(&self, device: &str, app_id: i32) -> bool {
        self.devices
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|d| d.cert_sha256 == device && d.apps.allows(app_id))
    }
}
