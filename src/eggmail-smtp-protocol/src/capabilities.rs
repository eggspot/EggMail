#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Capabilities {
    pub pipelining: bool,
    pub eight_bit_mime: bool,
    pub binary_mime: bool,
    pub enhanced_status_codes: bool,
    pub start_tls: bool,
    pub smtp_utf8: bool,
    pub chunking: bool,
    pub delivery_reports: bool,
    pub require_tls: bool,
    pub max_message_size: Option<u64>,
    pub auth_mechanisms: Vec<String>,
}

impl Capabilities {
    pub fn parse<'a>(extension_lines: impl IntoIterator<Item = &'a str>) -> Self {
        let mut capabilities = Self::default();
        for line in extension_lines {
            let mut words = line.split(' ').filter(|word| !word.is_empty());
            if let Some(keyword) = words.next() {
                capabilities.add(&keyword.to_ascii_uppercase(), words);
            }
        }

        capabilities
    }

    pub fn ehlo_lines(&self, greeting: String) -> Vec<String> {
        let size = self.max_message_size.map(|size| match size {
            0 => "SIZE".to_owned(),
            _ => format!("SIZE {size}"),
        });
        let auth = (!self.auth_mechanisms.is_empty()).then(|| format!("AUTH {}", self.auth_mechanisms.join(" ")));
        let flag = |is_offered: bool, keyword: &str| is_offered.then(|| keyword.to_owned());
        let extensions = [
            flag(self.pipelining, "PIPELINING"),
            size,
            flag(self.eight_bit_mime, "8BITMIME"),
            flag(self.binary_mime, "BINARYMIME"),
            flag(self.smtp_utf8, "SMTPUTF8"),
            flag(self.chunking, "CHUNKING"),
            flag(self.enhanced_status_codes, "ENHANCEDSTATUSCODES"),
            flag(self.delivery_reports, "DSN"),
            flag(self.require_tls, "REQUIRETLS"),
            flag(self.start_tls, "STARTTLS"),
            auth,
        ];
        std::iter::once(greeting).chain(extensions.into_iter().flatten()).collect()
    }

    fn add<'a>(&mut self, keyword: &'a str, mut parameters: impl Iterator<Item = &'a str>) {
        match keyword {
            "PIPELINING" => self.pipelining = true,
            "8BITMIME" => self.eight_bit_mime = true,
            "BINARYMIME" => self.binary_mime = true,
            "ENHANCEDSTATUSCODES" => self.enhanced_status_codes = true,
            "STARTTLS" => self.start_tls = true,
            "SMTPUTF8" => self.smtp_utf8 = true,
            "CHUNKING" => self.chunking = true,
            "DSN" => self.delivery_reports = true,
            "REQUIRETLS" => self.require_tls = true,
            "SIZE" => self.max_message_size = Some(parameters.next().and_then(|size| size.parse().ok()).unwrap_or(0)),
            _ => {
                let first_mechanism = keyword.strip_prefix("AUTH=");
                if keyword == "AUTH" || first_mechanism.is_some() {
                    first_mechanism.into_iter().chain(parameters).for_each(|mechanism| self.add_mechanism(mechanism));
                }
            }
        }
    }

    fn add_mechanism(&mut self, mechanism: &str) {
        let mechanism = mechanism.to_ascii_uppercase();
        if !mechanism.is_empty() && !self.auth_mechanisms.contains(&mechanism) {
            self.auth_mechanisms.push(mechanism);
        }
    }
}
