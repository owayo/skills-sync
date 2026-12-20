use gpui::{AssetSource, SharedString, Styled, Svg, px, rgb, svg};
use std::borrow::Cow;

pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        let lines = match path {
            "app-icon.png" => {
                return Ok(Some(Cow::Borrowed(include_bytes!(
                    "../assets/app-icon.png"
                ))));
            }
            "skill-sync.svg" => {
                return Ok(Some(Cow::Borrowed(include_bytes!(
                    "../assets/skill-sync.svg"
                ))));
            }
            "sync" => "M3 10a9 9 0 0 1 15-5l3 3m0-6v6h-6 M21 14a9 9 0 0 1-15 5l-3-3m0 6v-6h6",
            "home" => "M3 3h7v7H3z M14 3h7v7h-7z M3 14h7v7H3z M14 14h7v7h-7z",
            "layers" => "M2 7l10-5 10 5-10 5z M2 12l10 5 10-5 M2 17l10 5 10-5",
            "history" => "M3 4v6h6 M3.5 10a9 9 0 1 1 1 7 M12 7v5l3 2",
            "key" => "M10 10a6 6 0 1 1 4 4l-3 3H8v3H5v2H2v-4z M17 7h.01",
            "settings" => {
                "M10 2h4l.6 2.5 2.2 1.3 2.5-.8 2 3.5-1.9 1.8v3.4l1.9 1.8-2 3.5-2.5-.8-2.2 1.3L14 22h-4l-.6-2.5-2.2-1.3-2.5.8-2-3.5 1.9-1.8v-3.4L2.7 8.5l2-3.5 2.5.8 2.2-1.3z M15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0z"
            }
            "rules" => {
                "M3 6h4m4 0h10M3 18h10m4 0h4 M11 6a2 2 0 1 1-4 0 2 2 0 1 1 4 0 M17 18a2 2 0 1 1-4 0 2 2 0 1 1 4 0"
            }
            "edit" => "M4 16L17 3l4 4L8 20l-5 1z M14 6l4 4",
            "desktop" => "M4 4h16q2 0 2 2v10H2V6q0-2 2-2z M12 16v4 M8 20h8",
            "folder" => "M3 20h18V7H10L8 4H3z M3 10h18",
            "document" => "M14 2H5v20h14V7z M14 2v6h5 M9 12h6 M9 16h5",
            "copy" => "M9 9h12v12H9z M15 5V3H3v12h2",
            "plus" => "M4 12h16 M12 4v16",
            "filter" => "M3 5h18l-7 8v6l-4 2v-8z",
            "search" => "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0z M15 15l6 6",
            "trash" => "M3 6h18 M9 6V3h6v3 M5 6l1 15h12l1-15 M10 10v7 M14 10v7",
            "back" => "M20 12H4 M11 5l-7 7 7 7",
            "clock" => "M21 12a9 9 0 1 1-18 0 9 9 0 1 1 18 0z M12 7v5l4 2",
            "close" => "M6 6l12 12 M6 18L18 6",
            "check" => "M4 12l5 5L20 6",
            "join" => "M14 4h6v16h-6 M2 12h13 M10 7l5 5-5 5",
            "lock" => "M5 10h14v11H5z M8 10V7a4 4 0 0 1 8 0v3 M12 15v2",
            "pause" => "M8 5v14 M16 5v14",
            "play" => "M6 4l13 8-13 8z",
            "arrow" => "M5 19L19 5 M8 5h11v11",
            _ => return Ok(None),
        };
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path d="{lines}" stroke="black" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" fill="none"/></svg>"#
        );
        Ok(Some(Cow::Owned(svg.into_bytes())))
    }

    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

pub fn icon(name: &'static str, size: f32, color: u32) -> Svg {
    svg().path(name).size(px(size)).text_color(rgb(color))
}
