use super::*;
use crate::storage::management::Location;
use gpui::{
    Bounds, FocusHandle, Pixels, TitlebarOptions, WindowBounds, WindowOptions, point, size,
};
use std::{
    path::{Path, PathBuf},
    rc::Rc,
};

mod markdown;

fn monospace(body: Div) -> Div {
    let font = if cfg!(windows) { "Consolas" } else { "Menlo" };
    body.font_family(font)
        .text_size(px(13.))
        .line_height(px(21.))
}

struct Document {
    text: String,
    lines: Vec<usize>,
    blocks: Vec<markdown::Block>,
    truncated: bool,
}

impl Document {
    fn read(location: &Location) -> Result<Self> {
        let (text, truncated) = location.read_skill_preview()?;
        let clean = text.trim_start_matches('\u{feff}');
        ensure!(!clean.trim().is_empty(), t!("error.empty"));
        let blocks = markdown::parse(clean);
        let mut lines = vec![0];
        lines.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Ok(Self {
            text,
            lines,
            blocks,
            truncated,
        })
    }

    fn count(&self, source: bool) -> usize {
        if source {
            self.lines.len()
        } else {
            self.blocks.len()
        }
    }

    fn item(&self, i: usize, source: bool) -> Div {
        let outer = div()
            .w_full()
            .px_6()
            .when(i == 0, |d| d.pt_5())
            .when(i + 1 == self.count(source), |d| d.pb_5());
        if source {
            let end = self.lines.get(i + 1).copied().unwrap_or(self.text.len());
            let line = self.text[self.lines[i]..end].trim_end_matches(['\n', '\r']);
            outer.child(
                monospace(div())
                    .min_h(px(21.))
                    .text_color(rgb(INK))
                    .child(line.to_owned()),
            )
        } else {
            outer.child(div().pb_2().child(self.blocks[i].element()))
        }
    }
}

enum Content {
    Loading { _task: Task<()> },
    Ready(Rc<Document>),
    Failed(anyhow::Error),
}

const MIN_WIDTH: f32 = 500.;

fn preview_bounds(parent: Bounds<Pixels>, screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let gap = px(12.);
    let left = parent.left() - screen.left() - gap;
    let right = screen.right() - parent.right() - gap;
    let space = right.max(left);
    let width = if space >= px(MIN_WIDTH) {
        space.min(px(680.))
    } else {
        px(620.)
    }
    .min(screen.size.width);
    let height = px(680.).min(screen.size.height);
    // Keep the row actions on the right of the list accessible on narrow screens.
    let x = if right >= width {
        parent.right() + gap
    } else if left >= width {
        parent.left() - gap - width
    } else if right > left {
        screen.right() - width
    } else {
        screen.left()
    };
    let x = x.max(screen.left()).min(screen.right() - width);
    let y = parent.top().max(screen.top()).min(screen.bottom() - height);
    Bounds::new(point(x, y), size(width, height))
}

pub(super) struct Preview {
    skill: Skill,
    home: PathBuf,
    copy: usize,
    source: bool,
    content: Content,
    list: ListState,
    focus: FocusHandle,
}

impl Preview {
    pub(super) fn open(
        skill: &Skill,
        home: &Path,
        parent: &Window,
        cx: &mut Context<Screen>,
    ) -> Result<()> {
        let latest = last_modified(skill).context(t!("error.location_missing"))?;
        let copy = skill
            .locations
            .iter()
            .position(|l| l.modified == latest)
            .unwrap_or(0);
        let title = format!("{} — SKILL.md — {}", skill.name, crate::ui::APP_TITLE);
        let skill = skill.clone();
        let home = home.to_owned();
        let build = move |window: &mut Window, cx: &mut Context<Self>| {
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Self {
                content: Self::read(&skill.locations[copy], cx),
                skill,
                home,
                copy,
                source: false,
                list: ListState::new(0, ListAlignment::Top, px(140.)),
                focus,
            }
        };
        // ウィンドウの位置と大きさを保ち、前のスキルの読み込み結果は引き継がない。
        if let Some(handle) = cx
            .windows()
            .into_iter()
            .find(|w| w.downcast::<Self>().is_some())
        {
            return handle.update(cx, |_, window, cx| {
                window.replace_root(cx, build);
                window.set_window_title(&title);
                window.activate_window();
            });
        }

        let display = parent.display(cx);
        let bounds = match &display {
            Some(display) => preview_bounds(parent.bounds(), display.visible_bounds()),
            None => Bounds::centered(None, size(px(680.), px(680.)), cx),
        };
        let opening = cx.open_window(
            WindowOptions {
                display_id: display.map(|d| d.id()),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(MIN_WIDTH), px(380.))),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| build(window, cx)),
        );
        cx.spawn(async move |this, cx| {
            if let Err(error) = opening.await {
                let _ = this.update(cx, |screen, cx| {
                    if let Ok(app) = &mut screen.0 {
                        app.failure = Some(format!("{error:#}"));
                        cx.notify();
                    }
                });
            }
        })
        .detach();
        Ok(())
    }

    fn read(location: &Location, cx: &mut Context<Self>) -> Content {
        let location = location.clone();
        let read = cx.background_spawn(async move { Document::read(&location) });
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |preview, cx| {
                preview.content = match result {
                    Ok(doc) => {
                        preview.source |= doc.blocks.is_empty();
                        preview.list.reset(doc.count(preview.source));
                        Content::Ready(Rc::new(doc))
                    }
                    Err(err) => Content::Failed(err),
                };
                cx.notify();
            });
        });
        Content::Loading { _task: task }
    }

    fn load_copy(&mut self, copy: usize, cx: &mut Context<Self>) {
        self.copy = copy;
        self.content = Self::read(&self.skill.locations[copy], cx);
        cx.notify();
    }

    fn set_source(&mut self, source: bool) {
        if let Content::Ready(doc) = &self.content
            && self.source != source
        {
            self.source = source;
            self.list.reset(doc.count(source));
        }
    }

    fn copies(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut paths = stack().gap_1();
        for (j, location) in self.skill.locations.iter().enumerate() {
            let active = j == self.copy;
            let color = if active { TEAL } else { MUTED };
            let date = DateTime::<Local>::from(location.modified)
                .format(&t!("date.medium"))
                .to_string();
            let path = folders::display(&self.home, &location.display.join("SKILL.md"));
            let tab = row()
                .gap_2()
                .rounded_md()
                .px_2()
                .py_1()
                .flex_1()
                .min_w_0()
                .when(active, |d| d.bg(rgb(0xe2f2ee)))
                .when(!active, |d| d.hover(|d| d.bg(rgb(0xe5ebf2))))
                .child(icon(if active { "check" } else { "document" }, 15., color))
                .child(label(path, 13., color).min_w_0().flex_1())
                .child(label(date, 12., MUTED).flex_shrink_0())
                .id(("preview-location", j))
                .cursor_pointer()
                .on_click(cx.listener(move |view, _, _, cx| view.load_copy(j, cx)));
            let folder = row()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_md()
                .flex_shrink_0()
                .hover(|d| d.bg(rgb(0xe5ebf2)))
                .child(icon("folder", 15., TEAL))
                .child(bold(t!("preview.open"), 12., TEAL))
                .id(("open-preview-folder", j))
                .cursor_pointer()
                .on_click(cx.listener(move |view, _, _, cx| {
                    cx.open_with_system(&view.skill.locations[j].display);
                }));
            paths = paths.child(row().gap_1().flex_shrink_0().child(tab).child(folder));
        }
        div()
            .id("preview-copies")
            .max_h(px(110.))
            .overflow_y_scroll()
            .flex_shrink_0()
            .child(paths)
    }

    fn body(&self) -> Div {
        let body = stack()
            .flex_1()
            .min_h_0()
            .rounded_xl()
            .overflow_hidden()
            .border_1()
            .border_color(rgb(LINE))
            .bg(rgb(WHITE));
        match &self.content {
            Content::Loading { .. } => {
                body.items_center()
                    .justify_center()
                    .child(label(t!("preview.loading"), 14., MUTED))
            }
            Content::Failed(message) => body
                .items_center()
                .justify_center()
                .gap_2()
                .p_6()
                .child(bold(t!("preview.failed"), 16., INK))
                .child(label(message.to_string(), 14., MUTED)),
            Content::Ready(doc) => {
                let doc = doc.clone();
                let source = self.source;
                body.when(doc.truncated, |d| {
                    d.child(
                        label(
                            t!("preview.limit", limit = Location::PREVIEW_LIMIT / 1024)
                                .into_owned(),
                            13.,
                            0x8a530c,
                        )
                        .bg(rgb(0xfff6e3))
                        .px_6()
                        .py_2()
                        .flex_shrink_0(),
                    )
                })
                .child(
                    list(self.list.clone(), move |i, _, _| {
                        doc.item(i, source).into_any_element()
                    })
                    .flex_1()
                    .min_h_0()
                    .w_full(),
                )
            }
        }
    }
}

impl Render for Preview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut header = row().gap_2().flex_shrink_0().child(
            bold(self.skill.name.clone(), 20., INK)
                .flex_1()
                .min_w_0()
                .truncate(),
        );
        if let Content::Ready(doc) = &self.content
            && !doc.blocks.is_empty()
        {
            let mut modes = row()
                .h(px(40.))
                .p_1()
                .gap_1()
                .rounded_lg()
                .bg(rgb(0xe5ebf2));
            for (source, title) in [(false, t!("preview.view")), (true, t!("preview.source"))] {
                let active = source == self.source;
                let segment = row()
                    .h_full()
                    .px_3()
                    .rounded_md()
                    .when(active, |d| d.bg(rgb(TEAL)))
                    .when(!active, |d| d.hover(|d| d.bg(rgb(WHITE))))
                    .child(bold(title, 13., if active { WHITE } else { INK }));
                modes = modes.child(
                    segment
                        .id(("preview-mode", source as usize))
                        .cursor_pointer()
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.set_source(source);
                            cx.notify();
                        })),
                );
            }
            header = header.child(modes);
        }
        let refresh = button_body(t!("common.refresh"), "sync", false)
            .id("reload-preview")
            .cursor_pointer()
            .on_click(cx.listener(|view, _, _, cx| view.load_copy(view.copy, cx)));
        stack()
            .size_full()
            .bg(rgb(BG))
            .p_4()
            .gap_3()
            .track_focus(&self.focus)
            .on_key_down(|ev: &gpui::KeyDownEvent, window, _| {
                if ev.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(header.child(refresh))
            .child(self.copies(cx))
            .child(self.body())
    }
}

#[test]
fn preview_fits_beside_the_list_and_stays_on_its_display() {
    let frame = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
    let screen = frame(-2000., 30., 2000., 950.);
    let left = frame(-1990., 120., 990., 680.);
    let right = frame(-1000., 120., 990., 680.);
    assert!(preview_bounds(left, screen).left() >= left.right());
    assert!(preview_bounds(right, screen).right() <= right.left());
    let narrow = frame(0., 25., 1280., 650.);
    let preview = preview_bounds(frame(145., 0., 990., 680.), narrow);
    assert_eq!(preview.left(), narrow.left());
    assert_eq!(preview.top(), narrow.top());
    assert!(preview.bottom() <= narrow.bottom());
}
