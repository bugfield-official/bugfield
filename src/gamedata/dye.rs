//! Dyeing outfits: the colorants (DyeStuff.json), the random-dye palette pictures
//! (cfg/swirl/<id>.rgb, the client's built-in swirlnoisetexture pictures as raw RGB) and
//! GlobalConfig's Fashion_* settings.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use super::items::Items;
use super::rows;

/// A palette picture: RGB pixels, bottom row first (Texture2D.GetPixel's order).
#[derive(Debug, Default)]
pub struct Palette {
    pub width: u32,
    pub height: u32,
    rgb: Vec<u8>,
}

impl Palette {
    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * self.width + x) * 3) as usize;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }

    fn read(path: &Path) -> Result<Self> {
        let raw = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let word = |at: usize| u32::from_le_bytes(raw[at..at + 4].try_into().unwrap());
        if raw.len() < 8 {
            bail!("{}: too short", path.display());
        }
        let (width, height) = (word(0), word(4));
        let rgb = raw[8..].to_vec();
        if rgb.len() != (width * height * 3) as usize {
            bail!(
                "{}: {} bytes for {width}x{height}",
                path.display(),
                rgb.len()
            );
        }
        Ok(Palette { width, height, rgb })
    }
}

#[derive(Debug, Default)]
pub struct Dye {
    /// Colorant item -> its colour; None for a random colorant (DyeStuff NewDyeType 0).
    pub colorants: HashMap<u32, Option<[u8; 3]>>,
    /// Palette picture id -> the picture.
    pub palettes: HashMap<u32, Palette>,
    /// Dye slots per outfit (Fashion_ColoringPlan_Count).
    pub slots: u32,
    /// What buying a dye slot costs (Fashion_ColoringPlan_Price).
    pub slot_price: Option<(u32, i64)>,
    /// What dyeing a colour of one's own choosing costs (Fashion_Customize_Color_Price).
    pub custom_price: Option<(u32, i64)>,
    /// What copying a shared photo's dye costs (PhotoWall_CopyDye_Currency: item, amount).
    pub copy_price: Option<(u32, i64)>,
    /// A random dye's extra chance of the chosen colour (Fashion_dye_ProbabilityAdd, percent).
    pub chosen_bonus: f64,
    /// The number of dyes after which the next random dye gives the chosen colour
    /// (Fashion_DyeStuff_Num; the client shows the count as "n/5", and the Chinese tip says "after
    /// 5 dyes the next one is 100% the chosen colour"; the English tip's 10 is a translation slip).
    pub guarantee: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DyeRow {
    #[serde(rename = "ID")]
    id: u32,
    #[serde(default)]
    color_r: u8,
    #[serde(default)]
    color_g: u8,
    #[serde(default)]
    color_b: u8,
    /// EBagItemDyeType: 0 random, 1 fixed.
    #[serde(default)]
    new_dye_type: u32,
}

const FIXED: u32 = 1;

impl Dye {
    pub fn load(dir: &Path, items: &Items) -> Result<Self> {
        let colorants = rows::<DyeRow>(dir, "DyeStuff.json", "DyeData")?
            .into_iter()
            .map(|r| {
                let colour = (r.new_dye_type == FIXED).then_some([r.color_r, r.color_g, r.color_b]);
                (r.id, colour)
            })
            .collect();
        let mut palettes = HashMap::new();
        for entry in std::fs::read_dir(dir.join("swirl")).context("cfg/swirl: run sync_gamedata")? {
            let path = entry?.path();
            if let Some(id) = path.file_stem().and_then(|s| s.to_str()?.parse().ok()) {
                palettes.insert(id, Palette::read(&path)?);
            }
        }
        let number = |key, default: i64| items.global_number(key).unwrap_or(default);
        let copy_price = items
            .global_numbers("PhotoWall_CopyDye_Currency")
            .and_then(|v| Some((u32::try_from(*v.first()?).ok()?, *v.get(1)?)));
        Ok(Dye {
            colorants,
            palettes,
            slots: number("Fashion_ColoringPlan_Count", 5) as u32,
            slot_price: items.global_cost("Fashion_ColoringPlan_Price"),
            custom_price: items.global_cost("Fashion_Customize_Color_Price"),
            copy_price,
            chosen_bonus: number("Fashion_dye_ProbabilityAdd", 10) as f64 / 100.0,
            guarantee: number("Fashion_DyeStuff_Num", 5) as u32,
        })
    }
}
