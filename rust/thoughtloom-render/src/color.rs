//! Rollenfarben und Farbraum-Wandlung.
//!
//! Die Werte stammen 1:1 aus der bisherigen Palette: die Gruvbox-Farben
//! als Hintergrund und Text, je Rolle Fuellung und Rahmen. Die Karte bleibt
//! damit optisch dieselbe — der Renderer erfindet keine zweite Palette.

use thoughtloom_core::Role;

/// Farbe in sRGB-Kodierung, wie sie in der Palette steht.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    /// sRGB-Wert unveraendert als 0..1 — richtig fuer ein lineares Zielformat.
    pub fn to_encoded(self) -> [f32; 4] {
        [
            self.0 as f32 / 255.0,
            self.1 as f32 / 255.0,
            self.2 as f32 / 255.0,
            1.0,
        ]
    }

    /// sRGB nach linear — richtig fuer ein `*Srgb`-Zielformat, weil die GPU
    /// beim Schreiben linear -> sRGB kodiert.
    pub fn to_linear(self) -> [f32; 4] {
        [
            srgb_channel_to_linear(self.0),
            srgb_channel_to_linear(self.1),
            srgb_channel_to_linear(self.2),
            1.0,
        ]
    }

    /// Farbe passend zum Zielformat: linear bei `*Srgb`, sonst kodiert.
    pub fn to_target(self, target_is_srgb: bool) -> [f32; 4] {
        if target_is_srgb {
            self.to_linear()
        } else {
            self.to_encoded()
        }
    }

    /// Mischt in Richtung `other` (`t` = 0..1). Fuer den Block-LOD: die
    /// Rollenfarbe wird leicht aufgehellt, damit Bloecke auf dem dunklen
    /// Canvas lesbar bleiben.
    pub fn mix(self, other: Rgb, t: f32) -> Rgb {
        let t = t.clamp(0.0, 1.0);
        let blend = |a: u8, b: u8| -> u8 {
            let a = a as f32;
            let b = b as f32;
            (a + (b - a) * t).round().clamp(0.0, 255.0) as u8
        };
        Rgb(
            blend(self.0, other.0),
            blend(self.1, other.1),
            blend(self.2, other.2),
        )
    }
}

fn srgb_channel_to_linear(value: u8) -> f32 {
    let c = value as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

// Gruvbox dark — Hintergrund- und Textfarben.
pub const BG0: Rgb = Rgb(0x1d, 0x20, 0x21);
pub const BG: Rgb = Rgb(0x28, 0x28, 0x28);
pub const BG_SOFT: Rgb = Rgb(0x32, 0x30, 0x2f);
pub const BG1: Rgb = Rgb(0x3c, 0x38, 0x36);
pub const BG2: Rgb = Rgb(0x50, 0x49, 0x45);
pub const GRAY1: Rgb = Rgb(0x7c, 0x6f, 0x64);
pub const GRAY2: Rgb = Rgb(0x66, 0x5c, 0x54);
pub const FG0: Rgb = Rgb(0xfb, 0xf1, 0xc7);
pub const MUTED: Rgb = Rgb(0xa8, 0x99, 0x84);
pub const BLUE: Rgb = Rgb(0x83, 0xa5, 0x98);
pub const YELLOW: Rgb = Rgb(0xfa, 0xbd, 0x2f);
pub const GREEN: Rgb = Rgb(0xb8, 0xbb, 0x26);
pub const RED: Rgb = Rgb(0xfb, 0x49, 0x34);
pub const PURPLE: Rgb = Rgb(0xd3, 0x86, 0x9b);
pub const AQUA: Rgb = Rgb(0x8e, 0xc0, 0x7c);
pub const ORANGE: Rgb = Rgb(0xfe, 0x80, 0x19);

/// Hintergrundflaeche und Rahmenfarbe einer Rolle.
#[derive(Clone, Copy, Debug)]
pub struct RoleStyle {
    pub bg: Rgb,
    pub frame: Rgb,
}

/// Rollenstil je Rolle: Hintergrund und Rahmen.
pub fn role_style(role: Role) -> RoleStyle {
    match role {
        Role::Statement => RoleStyle { bg: BG1, frame: GRAY1 },
        Role::Question => RoleStyle { bg: BG_SOFT, frame: YELLOW },
        Role::Axiom => RoleStyle { bg: BG2, frame: RED },
        Role::Action => RoleStyle { bg: BG, frame: GREEN },
        Role::Definition => RoleStyle { bg: GRAY2, frame: BLUE },
        Role::Code => RoleStyle { bg: BG, frame: PURPLE },
        Role::Beleg => RoleStyle { bg: BG_SOFT, frame: ORANGE },
        Role::Ziel => RoleStyle { bg: BG2, frame: AQUA },
        Role::Entscheidung => RoleStyle { bg: BG, frame: MUTED },
    }
}

/// Anteil, um den die Rollenfarbe fuer den Block-LOD aufgehellt wird.
pub const BLOCK_LIGHTEN: f32 = 0.28;
