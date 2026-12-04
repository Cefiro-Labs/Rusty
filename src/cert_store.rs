//! Client certificates in the macOS Keychain (electronic certificates such
//! as FNMT ones, or any identity a company installs), for the VPN gateways.
//!
//! The VPNs run inside the gateway micro-VM, which cannot reach the
//! Keychain, so a chosen identity is exported once (macOS asks for
//! permission) and kept in Rusty's own Keychain entry for the gateway:
//!
//! - as PKCS#12 with a random password, for openconnect, IPsec and OpenVPN;
//! - as PEM certificate and private key, for openfortivpn, which only reads
//!   PEM.
//!
//! Identities whose key cannot leave its token (smart cards such as the
//! DNIe, or keys created as not exportable) cannot be exported, and say so.

use core_foundation::base::TCFType;
use core_foundation::data::CFData;
use core_foundation::string::CFString;
use security_framework::certificate::SecCertificate;
use security_framework::identity::SecIdentity;
use security_framework::item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult};

/// An identity (certificate with its private key) in the Keychain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityInfo {
    /// The certificate's subject, as Keychain Access shows it.
    pub label: String,
    /// E-mail addresses in the certificate, if any.
    pub detail: String,
    /// The certificate, DER: how the identity is found again to export it.
    pub der: Vec<u8>,
}

/// A Keychain identity, exported.
pub struct Exported {
    pub label: String,
    pub p12: Vec<u8>,
    /// The PKCS#12's password (random).
    pub password: String,
    /// The certificate, PEM.
    pub cert_pem: String,
    /// The private key, PEM, when macOS lets it out in the clear.
    pub key_pem: Option<String>,
}

fn identities() -> Result<Vec<SecIdentity>, String> {
    let found = ItemSearchOptions::new()
        .class(ItemClass::identity())
        .load_refs(true)
        .limit(Limit::All)
        .search();
    let found = match found {
        Ok(f) => f,
        // errSecItemNotFound: no identity at all.
        Err(e) if e.code() == -25300 => return Ok(Vec::new()),
        Err(e) => return Err(format!("no se pudo leer el Llavero: {e}")),
    };
    Ok(found
        .into_iter()
        .filter_map(|r| match r {
            SearchResult::Ref(Reference::Identity(id)) => Some(id),
            _ => None,
        })
        .collect())
}

/// The identities of the Keychain (login, System and smart cards), sorted by
/// name, without repeats.
pub fn list() -> Result<Vec<IdentityInfo>, String> {
    let mut out: Vec<IdentityInfo> = Vec::new();
    for id in identities()? {
        let Ok(cert) = id.certificate() else { continue };
        let der = cert.to_der();
        if out.iter().any(|i| i.der == der) {
            continue;
        }
        out.push(IdentityInfo {
            label: cert.subject_summary(),
            detail: cert.email_addresses().unwrap_or_default().join(", "),
            der,
        });
    }
    out.sort_by_key(|a| a.label.to_lowercase());
    Ok(out)
}

fn pem(tag: &str, der: &[u8]) -> String {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {tag}-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out.push_str(&format!("-----END {tag}-----\n"));
    out
}

fn random_password() -> Result<String, String> {
    use std::io::Read;
    let mut b = [0u8; 18];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .map_err(|e| e.to_string())?;
    use base64::Engine;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b))
}

/// `SecItemExport` of an identity as PKCS#12 protected by `password`.
fn export_p12(id: &SecIdentity, password: &str) -> Result<Vec<u8>, String> {
    use security_framework_sys::import_export::{SecItemExport, SecItemImportExportKeyParameters, kSecFormatPKCS12};
    let pass = CFString::new(password);
    let title = CFString::new("Rusty");
    let prompt = CFString::new("Rusty quiere exportar el certificado para usarlo en una VPN");
    let params = SecItemImportExportKeyParameters {
        version: 0,
        flags: 0,
        passphrase: pass.as_CFTypeRef(),
        alertTitle: title.as_concrete_TypeRef(),
        alertPrompt: prompt.as_concrete_TypeRef(),
        accessRef: std::ptr::null_mut(),
        keyUsage: std::ptr::null(),
        keyAttributes: std::ptr::null(),
    };
    let mut out = std::ptr::null();
    let status = unsafe { SecItemExport(id.as_CFTypeRef(), kSecFormatPKCS12, 0, &params, &mut out) };
    if status != 0 || out.is_null() {
        return Err(match status {
            // errSecDataNotAvailable / errSecPassphraseRequired / errSecAuthFailed / errSecUserCanceled
            -25316 | -25260 | -25293 | -128 => {
                "macOS no deja exportar este certificado: su clave no es exportable (tarjeta como el DNIe, o \
                 instalado como no exportable) o no has dado permiso"
                    .into()
            }
            s => format!("no se pudo exportar el certificado del Llavero (error {s})"),
        });
    }
    let data = unsafe { CFData::wrap_under_create_rule(out) };
    Ok(data.bytes().to_vec())
}

/// The private key in PEM (PKCS#1 for RSA, SEC1 for P-256/P-384), if macOS
/// lets it out.
fn key_pem(id: &SecIdentity) -> Option<String> {
    let key = id.private_key().ok()?;
    let raw = key.external_representation()?.bytes().to_vec();
    if raw.first() == Some(&0x30) {
        return Some(pem("RSA PRIVATE KEY", &raw));
    }
    // EC: 04 || X || Y || D
    let (oid, n): (&[u8], usize) = match raw.len() {
        97 => (&[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07], 32),
        145 => (&[0x2b, 0x81, 0x04, 0x00, 0x22], 48),
        _ => return None,
    };
    let (public, d) = raw.split_at(1 + 2 * n);
    Some(pem("EC PRIVATE KEY", &sec1(d, oid, public)))
}

/// DER of a SEC1 `ECPrivateKey`.
fn sec1(d: &[u8], oid: &[u8], public: &[u8]) -> Vec<u8> {
    fn tlv(tag: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        match body.len() {
            n if n < 0x80 => out.push(n as u8),
            n if n < 0x100 => out.extend([0x81, n as u8]),
            n => out.extend([0x82, (n >> 8) as u8, n as u8]),
        }
        out.extend_from_slice(body);
        out
    }
    let mut bits = vec![0u8];
    bits.extend_from_slice(public);
    let mut body = tlv(0x02, &[1]);
    body.extend(tlv(0x04, d));
    body.extend(tlv(0xa0, &tlv(0x06, oid)));
    body.extend(tlv(0xa1, &tlv(0x03, &bits)));
    tlv(0x30, &body)
}

/// Exports the identity whose certificate is `der`. macOS may ask the user
/// to allow it.
pub fn export(der: &[u8]) -> Result<Exported, String> {
    let id = identities()?
        .into_iter()
        .find(|i| i.certificate().is_ok_and(|c| c.to_der() == der))
        .ok_or_else(|| "el certificado ya no está en el Llavero".to_string())?;
    let cert: SecCertificate = id.certificate().map_err(|e| e.to_string())?;
    let password = random_password()?;
    let p12 = export_p12(&id, &password)?;
    Ok(Exported {
        label: cert.subject_summary(),
        p12,
        password,
        cert_pem: pem("CERTIFICATE", &cert.to_der()),
        key_pem: key_pem(&id),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sec1_and_pem() {
        let d = [7u8; 32];
        let mut public = vec![4u8];
        public.extend([1u8; 64]);
        let der = sec1(&d, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07], &public);
        assert_eq!(&der[..4], &[0x30, 0x77, 0x02, 0x01]);
        assert_eq!(der.len(), 0x79);
        let p = pem("EC PRIVATE KEY", &der);
        assert!(p.starts_with("-----BEGIN EC PRIVATE KEY-----\n") && p.ends_with("-----END EC PRIVATE KEY-----\n"));
        assert!(p.lines().all(|l| l.len() <= 64));
    }

    /// Reads the Keychain without exporting anything (no dialog).
    #[test]
    fn lists_identities() {
        let ids = list().unwrap();
        assert!(ids.windows(2).all(|w| w[0].der != w[1].der));
    }
}
