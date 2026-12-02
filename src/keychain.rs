//! SSH passwords in the macOS Keychain (service "Rusty", account = profile id).

use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

const SERVICE: &str = "Rusty";

pub fn get(id: &str) -> Option<String> {
    get_generic_password(SERVICE, id)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
}

pub fn set(id: &str, password: &str) {
    let _ = set_generic_password(SERVICE, id, password.as_bytes());
}

pub fn forget(id: &str) {
    let _ = delete_generic_password(SERVICE, id);
}
