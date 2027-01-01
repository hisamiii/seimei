//! Authentication modes for talking to a seimei server: none (--dev), password cookie, or P-256 device session.

use std::sync::{Arc, RwLock};

use crate::device::{Error as DeviceError, Session};

#[derive(Clone)]
pub enum AuthMode {
    /// Unauthenticated server (for example `seimei --dev` QA server).
    None,
    /// Browser-style password session cookie (`seimei=...` or `__Host-seimei=...`).
    Cookie(Arc<RwLock<Option<String>>>),
    /// Paired desktop ECDSA P-256 session (`Authorization: Bearer <token>`).
    Device(Arc<Session>),
}

impl AuthMode {
    pub fn none() -> Self {
        AuthMode::None
    }

    pub fn cookie(pair: String) -> Self {
        AuthMode::Cookie(Arc::new(RwLock::new(Some(pair))))
    }

    pub fn device(session: Arc<Session>) -> Self {
        AuthMode::Device(session)
    }

    /// Returns the stored session cookie pair (`name=value`), if any.
    pub fn cookie_value(&self) -> Option<String> {
        match self {
            AuthMode::None | AuthMode::Device(_) => None,
            AuthMode::Cookie(lock) => lock.read().unwrap().clone(),
        }
    }

    /// Resolves the HTTP header (`Authorization` or `Cookie`) for a request.
    pub async fn auth_header(&self) -> Result<Option<(&'static str, String)>, DeviceError> {
        match self {
            AuthMode::None => Ok(None),
            AuthMode::Cookie(lock) => {
                let val = lock.read().unwrap().clone();
                Ok(val.map(|c| ("Cookie", c)))
            }
            AuthMode::Device(session) => {
                let token = session.token().await?;
                Ok(Some(("Authorization", format!("Bearer {token}"))))
            }
        }
    }

    pub async fn on_unauthorized(&self, used_header: Option<&str>) {
        if let (AuthMode::Device(session), Some(hdr)) = (self, used_header)
            && let Some(tok) = hdr.strip_prefix("Bearer ")
        {
            session.refused(tok).await;
        }
    }

    pub fn uses_cookie(&self) -> bool {
        matches!(self, AuthMode::Cookie(_))
    }
}
