//! What went wrong, as the composer says it: macOS's `ComposerIssue`
//! cases this client can meet, with macOS's titles and buttons.
//!
//! An issue has a title, an optional detail line (where Linux says what
//! macOS cannot: the portal's refusal, the server's message), the unsent
//! text it keeps for Try Again, and can be dismissed.

/// The cases, macOS's names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    ModelBusy,
    SignIn,
    AccessDenied,
    CredentialsUnavailable,
    AccountChanged,
    NetworkRequirements,
    ScreenCaptureDenied,
    CaptureFailed,
    /// Linux: the desktop shared the screen without pointer and keyboard
    /// (macOS's Accessibility permission, in the portal's words).
    RemoteInteraction,
    /// Linux: the pointer and keyboard did not come up.
    InputFailed,
    ModelUnavailable,
    ServiceUnavailable,
    ConnectionFailed,
    Disconnected,
    ConversationEnded,
    TaskNotStarted,
    RequestTooLong,
    SafetyBlocked,
    CredentialsNotRenewed,
    /// Usage: out of it until a time, or the limit reached.
    OutOfUsage,
    /// A lost session could not continue its conversation.
    HistoryUnavailable,
}

/// A button of an issue: macOS's labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    CheckAccess,
    TryDefault,
    TryAgain,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Action::CheckAccess => "Check Again",
            Action::TryDefault => "Try Default",
            Action::TryAgain => "Try Again",
        }
    }
}

impl Kind {
    /// macOS's title, word for word.
    pub fn title(self) -> &'static str {
        match self {
            Kind::ModelBusy => "Model is busy",
            Kind::SignIn => "Sign in to ChatGPT to continue",
            Kind::AccessDenied => "This account doesn’t have Skydive access",
            Kind::CredentialsUnavailable => "Couldn’t read your ChatGPT account",
            Kind::AccountChanged => "Your ChatGPT account changed",
            Kind::NetworkRequirements => "Codex network requirements block Skydive",
            Kind::ScreenCaptureDenied => "Screen capture was blocked",
            Kind::CaptureFailed => "Couldn’t capture your screen",
            Kind::RemoteInteraction => "Allow remote interaction to control your desktop",
            Kind::InputFailed => "Couldn’t control the pointer and keyboard",
            Kind::ModelUnavailable => "This Skydive model is unavailable",
            Kind::ServiceUnavailable => "Skydive is unavailable",
            Kind::ConnectionFailed => "Couldn’t connect to Skydive",
            Kind::Disconnected => "Connection lost",
            Kind::ConversationEnded => "The conversation ended",
            Kind::TaskNotStarted => "Couldn’t start the task",
            Kind::RequestTooLong => "Shorten your request to send it",
            Kind::SafetyBlocked => "Action blocked by auto-review",
            Kind::CredentialsNotRenewed => "Couldn’t renew your ChatGPT credentials",
            Kind::OutOfUsage => "Out of usage",
            Kind::HistoryUnavailable => "Couldn’t restore the conversation",
        }
    }

    /// What the user can do about it, in plain words: the card's line
    /// under the title where nothing more particular is known.
    pub fn advice(self) -> Option<&'static str> {
        Some(match self {
            Kind::SignIn => "Open ChatGPT and sign in, then try again.",
            Kind::AccessDenied => "Skydive isn’t available on this ChatGPT account yet.",
            Kind::CredentialsUnavailable => "Make sure ChatGPT is running and signed in.",
            Kind::AccountChanged => "Start Skydive again to use the account ChatGPT has now.",
            Kind::NetworkRequirements => {
                "Your organization’s network settings for Codex don’t allow Skydive."
            }
            Kind::ScreenCaptureDenied => "Allow screen sharing when your desktop asks.",
            Kind::RemoteInteraction => "Allow remote control when your desktop asks.",
            Kind::InputFailed => "Your desktop didn’t let Skydive use the pointer and keyboard.",
            Kind::ConnectionFailed | Kind::Disconnected => {
                "Check your internet connection, then try again."
            }
            Kind::TaskNotStarted => "ChatGPT didn’t take up the request. Try sending it again.",
            Kind::HistoryUnavailable => "Try again to start a new conversation.",
            Kind::ModelBusy => "Wait a moment, then try again.",
            _ => return None,
        })
    }

    /// The buttons that go with it.
    pub fn actions(self) -> &'static [Action] {
        match self {
            Kind::AccessDenied => &[Action::CheckAccess],
            Kind::ModelUnavailable => &[Action::TryDefault],
            Kind::ModelBusy
            | Kind::CredentialsUnavailable
            | Kind::AccountChanged
            | Kind::ScreenCaptureDenied
            | Kind::CaptureFailed
            | Kind::RemoteInteraction
            | Kind::InputFailed
            | Kind::ServiceUnavailable
            | Kind::ConnectionFailed
            | Kind::Disconnected
            | Kind::ConversationEnded
            | Kind::TaskNotStarted
            | Kind::CredentialsNotRenewed
            | Kind::SignIn
            | Kind::HistoryUnavailable => &[Action::TryAgain],
            Kind::NetworkRequirements
            | Kind::RequestTooLong
            | Kind::SafetyBlocked
            | Kind::OutOfUsage => &[],
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub kind: Kind,
    /// The words on the pill: the kind's title.
    pub title: String,
    /// More words under the title, for the user: what to do.
    pub detail: Option<String>,
    /// What went wrong in a developer's words: for the log, not the card.
    pub technical: Option<String>,
    /// What the user had typed and did not get through: Try Again sends it.
    pub unsent: Option<String>,
}

impl Issue {
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            title: kind.title().to_string(),
            detail: kind.advice().map(str::to_string),
            technical: None,
            unsent: None,
        }
    }

    /// Plain words that say more than the kind's advice.
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        if !detail.trim().is_empty() {
            self.detail = Some(detail);
        }
        self
    }

    /// A developer's words for what went wrong: logged, not shown.
    pub fn technical(mut self, text: impl Into<String>) -> Self {
        let text = text.into();
        self.technical = (!text.trim().is_empty()).then_some(text);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_says_what_to_do_and_keeps_the_engineering_for_the_log() {
        let advice = Kind::ConnectionFailed.advice().map(str::to_string);
        // An empty detail leaves the advice.
        assert_eq!(
            Issue::new(Kind::ConnectionFailed).detail("  ").detail,
            advice
        );
        assert_eq!(
            Issue::new(Kind::ConnectionFailed).detail("Why.").detail,
            Some("Why.".into())
        );
        let issue = Issue::new(Kind::Disconnected).technical("The data channel closed.");
        assert_eq!(issue.detail.as_deref(), Kind::Disconnected.advice());
        assert_eq!(issue.technical.as_deref(), Some("The data channel closed."));
        // Every issue the user can fix by retrying has the button for it.
        assert_eq!(Kind::SignIn.actions(), &[Action::TryAgain]);
        assert_eq!(Action::CheckAccess.label(), "Check Again");
    }
}
