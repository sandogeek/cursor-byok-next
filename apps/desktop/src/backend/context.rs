//! The context-size presets the model picker publishes for local models.

use nsh_core::element::PropEnum;
use serde::{Deserialize, Serialize};

/// One of the context windows the picker offers.
///
/// Cursor carries the chosen one back as the `context` parameter of the
/// requested model; the local loop parses that as a token count, so this type
/// is the picker's vocabulary, not a local-loop model type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, PropEnum)]
pub enum ContextPreset {
    /// Cursor's own default.
    #[default]
    #[prop(rename = "200k")]
    #[serde(rename = "200k")]
    K200,
    #[prop(rename = "356k")]
    #[serde(rename = "356k")]
    K356,
    #[prop(rename = "500k")]
    #[serde(rename = "500k")]
    K500,
    #[prop(rename = "800k")]
    #[serde(rename = "800k")]
    K800,
    #[prop(rename = "1m")]
    #[serde(rename = "1m")]
    M1,
}

impl ContextPreset {
    /// Every preset, in picker order.
    pub const ALL: [Self; 5] = [Self::K200, Self::K356, Self::K500, Self::K800, Self::M1];

    /// The value Cursor sends as the model's `context` parameter.
    #[must_use]
    pub const fn value(self) -> &'static str {
        match self {
            Self::K200 => "200k",
            Self::K356 => "356k",
            Self::K500 => "500k",
            Self::K800 => "800k",
            Self::M1 => "1m",
        }
    }

    /// The preset as the picker names it.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::K200 => "200K",
            Self::K356 => "356K",
            Self::K500 => "500K",
            Self::K800 => "800K",
            Self::M1 => "1M",
        }
    }

    /// The preset as a number of tokens.
    #[must_use]
    pub const fn tokens(self) -> u64 {
        match self {
            Self::K200 => 200_000,
            Self::K356 => 356_000,
            Self::K500 => 500_000,
            Self::K800 => 800_000,
            Self::M1 => 1_000_000,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_round_trips_through_its_picker_value() {
        for preset in ContextPreset::ALL {
            let saved = serde_json::to_string(&preset).unwrap();
            assert_eq!(saved, format!("\"{}\"", preset.value()));
            assert_eq!(
                serde_json::from_str::<ContextPreset>(&saved).unwrap(),
                preset
            );
        }
    }

    #[test]
    fn the_default_is_the_preset_cursor_ships_with() {
        assert_eq!(ContextPreset::default(), ContextPreset::K200);
        assert_eq!(ContextPreset::default().label(), "200K");
    }
}
