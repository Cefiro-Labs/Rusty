//! SSH passwords in the macOS Keychain (service "Cefiro Terminal", account = profile id).

use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

const SERVICE: &str = "Cefiro Terminal";

pub fn get(id: &str) -> Option<String> {
    get_generic_password(SERVICE, id)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
}

/// `get` off the async threads: the Keychain can block on a system dialog,
/// and the runtime is shared by every connection.
pub async fn get_async(id: Option<String>) -> Option<String> {
    let id = id?;
    tokio::task::spawn_blocking(move || get(&id)).await.ok().flatten()
}

pub fn try_set(id: &str, password: &str) -> Result<(), String> {
    set_generic_password(SERVICE, id, password.as_bytes()).map_err(|e| tr!("couldn't save to the Keychain: {e}", e = e))
}

pub fn set(id: &str, password: &str) {
    if let Err(e) = try_set(id, password) {
        eprintln!("cefiro-terminal: {e}");
    }
}

pub fn forget(id: &str) {
    let _ = delete_generic_password(SERVICE, id);
}
