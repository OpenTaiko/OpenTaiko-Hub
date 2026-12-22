//! Asset source of the app: extra icons, then the component icon set.

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

// Lucide icons beyond the component set (ISC); add names here to use them
gpui_kit::assets::icon_assets!(pub ExtraIcons, [
    ArrowLeftRight,
    ArrowRightLeft,
    Book,
    Box,
    BrushCleaning,
    Camera,
    CircleQuestionMark,
    Contrast,
    Crown,
    Download,
    Equal,
    FileArchive,
    FileInput,
    FileMusic,
    FileOutput,
    FlaskConical,
    FolderPlus,
    GitBranch,
    Hammer,
    Handshake,
    House,
    Image,
    MailOpen,
    Music,
    Package,
    Pencil,
    Rocket,
    Save,
    Trash,
    Unlink,
    Upload,
    Wrench,
]);

// pictures by asset path; add a line per file under assets/images
const IMAGES: &[(&str, &[u8])] = &[
    ("images/arrow.webp", include_bytes!("../assets/images/arrow.webp")),
    ("images/optk.webp", include_bytes!("../assets/images/optk.webp")),
    ("images/optkkun.webp", include_bytes!("../assets/images/optkkun.webp")),
    ("images/peepo.webp", include_bytes!("../assets/images/peepo.webp")),
    (
        "images/peepoPreview.webp",
        include_bytes!("../assets/images/peepoPreview.webp"),
    ),
    (
        "images/peepoSDL3.webp",
        include_bytes!("../assets/images/peepoSDL3.webp"),
    ),
    (
        "images/peepoSamyuu.webp",
        include_bytes!("../assets/images/peepoSamyuu.webp"),
    ),
    (
        "images/songsubmission.webp",
        include_bytes!("../assets/images/songsubmission.webp"),
    ),
    (
        "images/songsuggestion.webp",
        include_bytes!("../assets/images/songsuggestion.webp"),
    ),
    ("images/subedit.webp", include_bytes!("../assets/images/subedit.webp")),
    ("images/tjatools.webp", include_bytes!("../assets/images/tjatools.webp")),
];

/// Extra icons and pictures with a fallback to `gpui_kit::assets::Assets`.
#[derive(Clone, Copy, Debug, Default)]
pub struct AppAssets;

impl AssetSource for AppAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(bytes) = ExtraIcons.load(path)? {
            return Ok(Some(bytes));
        }
        if let Some((_, bytes)) = IMAGES.iter().find(|(name, _)| *name == path) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        gpui_kit::assets::Assets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path)?;
        paths.extend(ExtraIcons.list(path)?);
        paths.extend(
            IMAGES
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        paths.sort();
        paths.dedup();
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::assets::IconName;

    /// Every icon name written under src/.
    fn icons_in_sources(dir: &std::path::Path, found: &mut std::collections::BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                icons_in_sources(&path, found);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                for (at, _) in text.match_indices("IconName::") {
                    let name: String = text[at + 10..]
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric())
                        .collect();
                    if name.starts_with(|c: char| c.is_ascii_uppercase()) && name != "ALL" {
                        found.insert(name);
                    }
                }
            }
        }
    }

    #[test]
    fn every_icon_in_use_resolves() {
        let mut names = std::collections::BTreeSet::new();
        icons_in_sources(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut names,
        );
        // the parse found the rail icons at least
        assert!(names.contains("House"));
        let blank: Vec<_> = names
            .iter()
            .filter(|name| {
                let icon = IconName::ALL.iter().find(|icon| format!("{icon:?}") == **name);
                let Some(icon) = icon else {
                    return true;
                };
                !matches!(AppAssets.load(&icon.path()), Ok(Some(_)))
            })
            .collect();
        assert!(blank.is_empty(), "add to ExtraIcons: {blank:?}");
    }
}
