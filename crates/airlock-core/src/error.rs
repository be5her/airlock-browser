//! Errors are part of the agent interface: every failure carries a stable code
//! and, where we know one, the next thing to try.

use airlock_cdp::{CdpError, LaunchError};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Code {
    BadRequest,
    SessionNotFound,
    SessionLimit,
    TabNotFound,
    /// The element is in another tab than the one the call works in.
    WrongTab,
    StaleRef,
    ElementDisabled,
    ElementNotVisible,
    ElementObscured,
    ElementReadonly,
    NotEditable,
    NotASelect,
    NotCheckable,
    OptionNotFound,
    /// Nothing has the name that a step gave.
    ElementNotFound,
    /// More than one thing has it.
    Ambiguous,
    InvalidValue,
    NavigationFailed,
    OriginBlocked,
    Timeout,
    TabLimit,
    PageCrashed,
    PageUnresponsive,
    BrowserGone,
    AccountNotFound,
    AccountInUse,
    AccountNotSignedIn,
    /// Something only the user may do.
    UserOnly,
    /// The user said no.
    Declined,
    /// The user has not answered yet.
    AwaitingUser,
    /// Nobody is there to answer.
    ApprovalUnavailable,
    /// The settings of the account or the session rule it out.
    ReadOnlyAccount,
    /// The user is working in the page right now.
    UserInControl,
    /// The user has told the agent to wait.
    Paused,
    VaultLocked,
    VaultUnavailable,
    Internal,
}

impl Code {
    pub fn from_page(s: &str) -> Self {
        match s {
            "STALE_REF" => Code::StaleRef,
            "ELEMENT_DISABLED" => Code::ElementDisabled,
            "ELEMENT_NOT_VISIBLE" => Code::ElementNotVisible,
            "ELEMENT_OBSCURED" => Code::ElementObscured,
            "ELEMENT_READONLY" => Code::ElementReadonly,
            "NOT_EDITABLE" => Code::NotEditable,
            "NOT_A_SELECT" => Code::NotASelect,
            "NOT_CHECKABLE" => Code::NotCheckable,
            "OPTION_NOT_FOUND" => Code::OptionNotFound,
            "OPTION_DISABLED" => Code::ElementDisabled,
            "ELEMENT_NOT_FOUND" => Code::ElementNotFound,
            "AMBIGUOUS" => Code::Ambiguous,
            "INVALID_VALUE" => Code::InvalidValue,
            _ => Code::Internal,
        }
    }
}

impl std::fmt::Display for Code {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = serde_json::to_value(self).ok();
        f.write_str(s.as_ref().and_then(|v| v.as_str()).unwrap_or("INTERNAL"))
    }
}

#[derive(Debug, Clone, thiserror::Error, Serialize)]
#[error("{code}: {message}")]
pub struct Error {
    pub code: Code,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Text that came from the page. Kept apart so it is only ever shown inside an
    /// untrusted block.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page_detail: Option<String>,
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    pub fn new(code: Code, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            hint: None,
            page_detail: None,
        }
    }

    pub fn from_page(mut self, detail: impl Into<String>) -> Self {
        self.page_detail = Some(detail.into());
        self
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn bad(message: impl Into<String>) -> Self {
        Self::new(Code::BadRequest, message)
    }
}

impl From<CdpError> for Error {
    fn from(e: CdpError) -> Self {
        let code = match &e {
            CdpError::Closed => Code::BrowserGone,
            CdpError::Timeout(_) => Code::Timeout,
            CdpError::Protocol { .. } => Code::Internal,
        };
        Self::new(code, e.to_string())
    }
}

impl From<airlock_vault::Error> for Error {
    fn from(e: airlock_vault::Error) -> Self {
        use airlock_vault::Error as V;
        let code = match &e {
            V::NotFound(_) => Code::AccountNotFound,
            V::InUse(_) => Code::AccountInUse,
            V::Exists(_) | V::BadAlias(_) | V::BadSite(..) | V::SiteNeeded(..) => Code::BadRequest,
            V::Locked => Code::VaultLocked,
            V::WrongPassphrase | V::ShortPassphrase => Code::BadRequest,
            _ => Code::VaultUnavailable,
        };
        let hint = match code {
            Code::AccountNotFound => Some("list_accounts shows the accounts that exist"),
            Code::AccountInUse => Some(
                "another Airlock process is using it; it is free again when that one closes it",
            ),
            Code::VaultLocked => Some("ask the user to unlock it in the Airlock app"),
            _ => None,
        };
        Self {
            hint: hint.map(Into::into),
            ..Self::new(code, e.to_string())
        }
    }
}

impl From<LaunchError> for Error {
    fn from(e: LaunchError) -> Self {
        Self::new(Code::BrowserGone, e.to_string())
    }
}
