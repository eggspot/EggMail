pub const ABSOLUTE_MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MimeLimits {
    pub max_header_bytes: usize,
    pub max_header_count: usize,
    pub max_line_length: usize,
    pub max_header_value_bytes: usize,
    pub max_depth: usize,
    pub max_parts: usize,
    pub max_decoded_bytes: usize,
    pub max_parameters: usize,
    pub max_addresses: usize,
    pub max_boundary_length: usize,
}

impl Default for MimeLimits {
    fn default() -> Self {
        Self {
            max_header_bytes: 256 * 1024,
            max_header_count: 1000,
            max_line_length: 998,
            max_header_value_bytes: 64 * 1024,
            max_depth: 20,
            max_parts: 1000,
            max_decoded_bytes: 64 * 1024 * 1024,
            max_parameters: 64,
            max_addresses: 1000,
            max_boundary_length: 200,
        }
    }
}

impl MimeLimits {
    pub(crate) fn effective_max_depth(&self) -> usize {
        self.max_depth.min(ABSOLUTE_MAX_DEPTH)
    }
}
