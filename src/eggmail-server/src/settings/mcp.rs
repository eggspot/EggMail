use super::Settings;
use super::reader::SettingsReader;

pub const MCP_PATH: &str = "/mcp";

#[derive(Debug, Clone)]
pub struct McpSettings {
    pub enabled: bool,
    pub allow_registration: bool,
}

impl McpSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            enabled: reader.value("Mcp:Enabled", true),
            allow_registration: reader.value("Mcp:AllowRegistration", true),
        }
    }
}

impl Settings {
    pub fn mcp_url(&self) -> Option<String> {
        let origin = self.dashboard.public_origin().filter(|_| self.mcp.enabled)?;
        Some(format!("{origin}{MCP_PATH}"))
    }
}
