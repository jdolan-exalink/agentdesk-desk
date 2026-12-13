//! Licencias de Escritorio remoto (RDS CAL) que entregan los Windows Server, guardadas en
//! esta PC como hace mstsc. Con la licencia guardada el servidor no emite una nueva (ni una
//! temporal) en cada conexión, y cada PC se presenta con su propio identificador de equipo
//! en vez de uno en ceros compartido por todos los clientes AgentDesk.

use std::path::PathBuf;

use base64::Engine as _;
use ironrdp_connector::{ConnectorResult, LicenseCache};
use ironrdp_pdu::rdp::server_license::LicenseInformation;
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
struct Store {
    /// Identificador de equipo para el licenciamiento (se crea una vez por PC).
    #[serde(default)]
    hwid: Option<[u32; 4]>,
    #[serde(default)]
    licenses: Vec<Stored>,
}

#[derive(Serialize, Deserialize, Clone)]
struct Stored {
    version: u32,
    scope: String,
    company_name: String,
    product_id: String,
    /// Licencia tal como la entregó el servidor (base64).
    license: String,
}

impl Stored {
    fn matches(&self, i: &LicenseInformation) -> bool {
        self.version == i.version
            && self.scope.eq_ignore_ascii_case(&i.scope)
            && self.company_name == i.company_name
            && self.product_id == i.product_id
    }
}

#[derive(Debug)]
pub struct FileLicenseCache {
    path: PathBuf,
}

impl FileLicenseCache {
    pub fn new() -> Self {
        Self { path: crate::config::app_data_dir().join("rdp_licenses.json") }
    }

    #[cfg(test)]
    fn at(path: PathBuf) -> Self {
        Self { path }
    }

    fn load(&self) -> Store {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self, st: &Store) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(st) {
            let _ = std::fs::write(&self.path, s);
        }
    }

    /// Identificador de equipo para el licenciamiento: aleatorio, creado la primera vez.
    pub fn hardware_id(&self) -> [u32; 4] {
        let mut st = self.load();
        if let Some(h) = st.hwid {
            return h;
        }
        let h: [u32; 4] = [rand::random(), rand::random(), rand::random(), rand::random()];
        st.hwid = Some(h);
        self.save(&st);
        h
    }
}

impl LicenseCache for FileLicenseCache {
    fn get_license(&self, info: LicenseInformation) -> ConnectorResult<Option<Vec<u8>>> {
        let st = self.load();
        Ok(st
            .licenses
            .iter()
            .find(|l| l.matches(&info))
            .and_then(|l| base64::engine::general_purpose::STANDARD.decode(&l.license).ok()))
    }

    fn store_license(&self, info: LicenseInformation) -> ConnectorResult<()> {
        let mut st = self.load();
        st.licenses.retain(|l| !l.matches(&info));
        st.licenses.push(Stored {
            version: info.version,
            scope: info.scope.clone(),
            company_name: info.company_name.clone(),
            product_id: info.product_id.clone(),
            license: base64::engine::general_purpose::STANDARD.encode(&info.license_info),
        });
        self.save(&st);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(scope: &str, data: &[u8]) -> LicenseInformation {
        LicenseInformation {
            version: 0x0006_0000,
            scope: scope.into(),
            company_name: "Microsoft Corporation".into(),
            product_id: "A02".into(),
            license_info: data.to_vec(),
        }
    }

    #[test]
    fn stores_and_finds_license_and_keeps_hwid() {
        let dir = std::env::temp_dir().join(format!("agentdesk-lic-{}", uuid::Uuid::new_v4()));
        let c = FileLicenseCache::at(dir.join("rdp_licenses.json"));
        assert!(c.get_license(info("microsoft.com", &[])).unwrap().is_none());
        let h = c.hardware_id();
        c.store_license(info("microsoft.com", &[1, 2, 3])).unwrap();
        c.store_license(info("microsoft.com", &[4, 5])).unwrap();
        assert_eq!(c.get_license(info("MICROSOFT.COM", &[])).unwrap(), Some(vec![4, 5]));
        assert!(c.get_license(info("otro", &[])).unwrap().is_none());
        assert_eq!(c.hardware_id(), h);
        let _ = std::fs::remove_dir_all(dir);
    }
}
