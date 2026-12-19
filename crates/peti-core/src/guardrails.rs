use crate::storage::Space;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationAction {
    Delete,
    Overwrite,
    Move,
    RestoreVersion,
}

impl MutationAction {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Delete => "Delete",
            Self::Overwrite => "Overwrite",
            Self::Move => "Move / Rename",
            Self::RestoreVersion => "Restore Version",
        }
    }

    pub const fn verb(self) -> &'static str {
        match self {
            Self::Delete => "delete",
            Self::Overwrite => "overwrite",
            Self::Move => "move or rename",
            Self::RestoreVersion => "restore an older version of",
        }
    }
}

/// Guardrail helper determining whether a mutation on a Space requires typed confirmation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProtectedConfirmation {
    pub action: MutationAction,
    pub space_name: String,
    pub requires_typed_confirmation: bool,
}

impl ProtectedConfirmation {
    pub fn for_space(space: &Space, action: MutationAction) -> Self {
        Self {
            action,
            space_name: space.name.clone(),
            requires_typed_confirmation: space.is_protected,
        }
    }

    /// Expected phrase the user must type to confirm a mutation on a protected Space.
    pub fn expected_phrase(&self) -> &str {
        self.space_name.trim()
    }

    /// Validate user input against the expected confirmation phrase.
    /// Non-protected Spaces always validate cleanly.
    pub fn validate(&self, input: &str) -> bool {
        if !self.requires_typed_confirmation {
            return true;
        }
        input.trim() == self.expected_phrase()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuardrailError {
    ReadOnlyMode,
    ProtectedSpace(String),
}

impl std::fmt::Display for GuardrailError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReadOnlyMode => write!(
                f,
                "mutation denied: MCP server is running in read-only mode"
            ),
            Self::ProtectedSpace(name) => {
                write!(f, "mutation denied: Space '{name}' is marked as protected")
            }
        }
    }
}

impl std::error::Error for GuardrailError {}

/// Reusable guardrail check for MCP (Phase 3) and automated mutation callers.
pub fn check_mcp_mutation_allowed(
    space: &Space,
    read_only_flag: bool,
) -> Result<(), GuardrailError> {
    if read_only_flag {
        return Err(GuardrailError::ReadOnlyMode);
    }
    if space.is_protected {
        return Err(GuardrailError::ProtectedSpace(space.name.clone()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::AuthConfig;

    fn make_space(name: &str, is_protected: bool) -> Space {
        Space::new(
            name.to_string(),
            "#2FD3A0".to_string(),
            None,
            is_protected,
            AuthConfig::TempCredentials {
                region: "us-east-1".to_string(),
                endpoint_url: None,
                force_path_style: false,
            },
            0,
        )
    }

    #[test]
    fn protected_confirmation_validates_exact_trimmed_space_name() {
        let prod = make_space("Prod AWS", true);
        let conf = ProtectedConfirmation::for_space(&prod, MutationAction::Delete);
        assert!(conf.requires_typed_confirmation);
        assert_eq!(conf.expected_phrase(), "Prod AWS");
        assert!(!conf.validate(""));
        assert!(!conf.validate("prod aws"));
        assert!(!conf.validate("Prod"));
        assert!(conf.validate("Prod AWS"));
        assert!(conf.validate("  Prod AWS  "));

        let dev = make_space("Dev Sandbox", false);
        let dev_conf = ProtectedConfirmation::for_space(&dev, MutationAction::Overwrite);
        assert!(!dev_conf.requires_typed_confirmation);
        assert!(dev_conf.validate(""));
    }

    #[test]
    fn mcp_mutation_guardrail_enforces_read_only_and_protected() {
        let prod = make_space("Prod AWS", true);
        let dev = make_space("Dev Sandbox", false);

        assert_eq!(check_mcp_mutation_allowed(&dev, false), Ok(()));
        assert_eq!(
            check_mcp_mutation_allowed(&dev, true),
            Err(GuardrailError::ReadOnlyMode)
        );
        assert_eq!(
            check_mcp_mutation_allowed(&prod, false),
            Err(GuardrailError::ProtectedSpace("Prod AWS".to_string()))
        );
        assert_eq!(
            check_mcp_mutation_allowed(&prod, true),
            Err(GuardrailError::ReadOnlyMode)
        );
    }
}
