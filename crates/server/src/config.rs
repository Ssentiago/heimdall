use std::env;

/// Port the HTTP server binds to. Read from the `PORT` environment variable,
/// falling back to 3000 when it is unset or unparsable.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub port: u16,
}

impl Default for Config {
    fn default() -> Self {
        Self { port: 3000 }
    }
}

impl Config {
    pub fn from_env() -> Self {
        let port = env::var("PORT")
            .ok()
            .and_then(|value| value.parse::<u16>().ok())
            .unwrap_or_else(|| Self::default().port);
        Self { port }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_to_default_port() {
        assert_eq!(Config::default().port, 3000);
    }
}
