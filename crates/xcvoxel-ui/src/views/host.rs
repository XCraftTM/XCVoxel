//! Keeps the pages that have a state of their own.

use gpui_kit::prelude::*;
use gpui_kit::{AnyView, Context, Entity, Window, div};

use super::discover::DiscoverPage;
use super::instance::InstancePage;
use super::playtime::PlaytimePage;
use super::project::ProjectPage;
use super::screenshots::ScreenshotsTab;
use super::skins::SkinsPage;
use crate::shell::XcVoxelShell;
use crate::state::Page;

/// Pages that still look the same on the way back.
const KEPT: usize = 12;

/// Child view of the shell, so pages can read the shell while they are created and drawn.
pub struct PageHost {
    shell: Entity<XcVoxelShell>,
    /// Pages that were open last, the newest at the end.
    pages: Vec<(Page, AnyView)>,
}

impl PageHost {
    pub fn new(shell: Entity<XcVoxelShell>) -> Self {
        Self { shell, pages: Vec::new() }
    }

    /// Create the pages again, for example in another language.
    pub fn forget(&mut self) {
        self.pages.clear();
    }

    fn create(&self, page: &Page, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        let shell = self.shell.clone();
        match page {
            Page::Instance(id, _) => cx.new(|cx| InstancePage::new(shell, id.clone(), cx)).into(),
            Page::Discover(browse) => {
                cx.new(|cx| DiscoverPage::new(shell, browse.clone(), window, cx)).into()
            }
            Page::Project(browse, project) => {
                cx.new(|cx| ProjectPage::new(shell, browse.clone(), project.clone(), cx)).into()
            }
            Page::Skins => cx.new(|cx| SkinsPage::new(shell, cx)).into(),
            Page::Screenshots => cx.new(|cx| ScreenshotsTab::global(shell, window, cx)).into(),
            Page::Playtime => cx.new(|_| PlaytimePage::new(shell)).into(),
            // Drawn by the shell itself.
            Page::Library | Page::Settings(_) => cx.new(|_| gpui_kit::Empty).into(),
        }
    }
}

/// Whether one view shows both pages.
pub fn share_a_view(a: &Page, b: &Page) -> bool {
    match (a, b) {
        (Page::Instance(a, _), Page::Instance(b, _)) => a == b,
        (Page::Discover(_), Page::Discover(_)) | (Page::Settings(_), Page::Settings(_)) => true,
        _ => a == b,
    }
}

impl Render for PageHost {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.shell.read(cx).state.page().clone();
        let kept = self.pages.iter().position(|(kept, _)| share_a_view(kept, &page));
        let view = match kept {
            Some(ix) => self.pages.remove(ix).1,
            None => self.create(&page, window, cx),
        };
        self.pages.push((page, view.clone()));
        // Evict oldest pages past KEPT, keeping Discover alive as long as non-Discover pages
        // can be dropped first so deep Project browsing still returns to the exact scroll spot.
        while self.pages.len() > KEPT {
            let drop_ix = self
                .pages
                .iter()
                .position(|(kept, _)| !matches!(kept, Page::Discover(_)))
                .unwrap_or(0);
            self.pages.remove(drop_ix);
        }
        div().size_full().child(view)
    }
}
