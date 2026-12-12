//! Collection pages as the Music Browser lists them: discs, releases and
//! other destinations, their headings, covers and columns.
use crate::catalog::discs::{Disc, Release, Shelf, ShelfLink};
use crate::playback::playback_indicator::{AncestorPlayback, Playback, SLOT, icon_slot};
use crate::ui::facts::Facts;
use crate::{
    artwork::{
        ThumbnailSource,
        cover::{CoverQuery, Subject, View},
    },
    browse::table::{
        ARTIST_CREDIT_FIELDS, ColumnInteraction, ContextKind, Field, Layout, SHELF_FIELDS,
        TableColumns, Viewport, reselect,
    },
    ui::theme::materials,
};
use gpui_kit::{
    assets::IconName,
    component::{
        Icon, h_flex,
        table::{Column, ColumnSort, TableDelegate, TableState},
    },
    prelude::*,
    *,
};
use library_core::library::{self, DiscRef, Track};
use library_core::store::{Mark, Term};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViewMode {
    #[default]
    Tracks,
    Releases,
    Tree,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseLayout {
    #[default]
    Automatic,
    Single,
}

/// How collections are presented and which physical folders include descendants.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewPrefs {
    pub mode: ViewMode,
    /// Whether Tracks groups a collection's recordings by release. Tracks
    /// is a flat table unless the listener groups it.
    pub grouped: bool,
    pub release_layout: ReleaseLayout,
    /// The width the listener gave a release's identity beside its tracks,
    /// at the standard type size. The default composition otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_width: Option<f32>,
    pub subfolders: Vec<SubfolderRule>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubfolderRule {
    pub path: PathBuf,
    pub include: bool,
}
/// Remembered folder choices beyond this many forget the oldest.
const RULES: usize = 256;
impl ViewPrefs {
    /// Whether `folder` is browsed with its subfolders: the choice made for
    /// it or its nearest ancestor, or not.
    pub fn includes_subfolders(&self, folder: &Path) -> bool {
        self.subfolder_rule(folder).is_some_and(|r| r.include)
    }
    pub fn subfolder_rule(&self, folder: &Path) -> Option<&SubfolderRule> {
        self.subfolders
            .iter()
            .filter(|r| library::within(folder, &r.path))
            .max_by_key(|r| r.path.as_os_str().len())
    }
    /// Records a choice for `folder` and everything beneath it, replacing
    /// earlier choices made inside it.
    pub fn set_subfolders(&mut self, folder: &Path, include: bool) {
        self.subfolders
            .retain(|r| !library::within(&r.path, folder));
        self.subfolders.push(SubfolderRule {
            path: folder.to_owned(),
            include,
        });
        let excess = self.subfolders.len().saturating_sub(RULES);
        self.subfolders.drain(..excess);
    }
}
impl Shelf {
    pub fn key(&self) -> crate::browse::table::RowKey {
        match self {
            Self::Disc(d) => crate::browse::table::RowKey::Disc(d.id.clone()),
            Self::Release(r) => crate::browse::table::RowKey::Release(r.key.clone()),
            Self::Link(link, _) => crate::browse::table::RowKey::Link(*link),
            Self::Artist(artist) => crate::browse::table::RowKey::Artist(artist.id),
        }
    }

    /// Where activating the row goes, for rows that name another destination.
    pub fn destination(&self) -> Option<crate::catalog::Location> {
        match self {
            Self::Link(link, _) => Some(link.location()),
            Self::Artist(artist) => Some(crate::catalog::Location::Artist {
                id: artist.id,
                name: artist.name.clone(),
            }),
            Self::Disc(_) | Self::Release(_) => None,
        }
    }
}

mod paging;
pub(crate) use paging::{ShelfIndex, ShelfPage};

pub struct Discs {
    rows: Vec<Shelf>,
    page: Option<ShelfPage>,
    original: Arc<[Shelf]>,
    pub(crate) shelf_layout: Layout,
    directory_layout: Layout,
    /// The Artists list: each artist credit and how many Tracks it has.
    pub(crate) artist_credit_layout: Layout,
    columns: ColumnInteraction,
    pub(crate) sort: Option<(Field, ColumnSort)>,
    pub directory_label: Option<&'static str>,
    pub empty: SharedString,
    /// Where the commands of the rows' menus go.
    pub browser: Option<WeakEntity<crate::browse::browser::Browser>>,
    /// Opens a row's destination in another browser.
    pub router: Option<Entity<crate::browse::router::Router>>,
    pub tracks: Option<WeakEntity<TableState<crate::browse::table::MusicTable>>>,
    /// A bookmark whose anchor row is not listed yet.
    pub(crate) held: Option<Viewport>,
}
impl crate::browse::table::HoldsViewport for Discs {
    fn held_viewport(&mut self) -> &mut Option<Viewport> {
        &mut self.held
    }
}
impl Discs {
    pub fn new(
        browser: WeakEntity<crate::browse::browser::Browser>,
        tracks: WeakEntity<TableState<crate::browse::table::MusicTable>>,
        shelf_layout: Layout,
        artist_credit_layout: Layout,
    ) -> Self {
        Self {
            browser: Some(browser),
            router: None,
            tracks: Some(tracks),
            rows: Vec::new(),
            page: None,
            original: Arc::default(),
            held: None,
            shelf_layout,
            directory_layout: Layout::for_fields(&[Field::Title]),
            artist_credit_layout,
            columns: ColumnInteraction::default(),
            sort: None,
            directory_label: None,
            empty: SharedString::default(),
        }
    }

    pub(crate) fn row_height(&self) -> f32 {
        if self.directory_label == Some(ARTIST) {
            crate::browse::table::row_height()
        } else {
            crate::browse::table::artwork_row_height(SHELF_COVER)
        }
    }
    /// Whether the rows are playlists or collections, each presented by its
    /// identity, name and contents. The list needs no column heading: the
    /// tab and the breadcrumb already name it.
    pub(crate) fn lists_identities(&self) -> bool {
        self.directory_label.is_some_and(|label| label != ARTIST)
    }
    /// What a playlist or collection holds, or why it cannot be browsed,
    /// and the indexer's work on a collection.
    fn link_detail(
        &self,
        link: ShelfLink,
        cx: &App,
    ) -> Option<(Facts, bool, Option<crate::catalog::ScanStatus>)> {
        let browser = self.browser.as_ref()?.upgrade()?;
        let catalog = browser.read(cx).catalog.read(cx);
        Some(match link {
            ShelfLink::Playlist(id) => {
                let p = catalog.playlist(id)?;
                let text = if p.entries == 0 {
                    Facts::new(["Empty".to_owned()])
                } else {
                    Disc::extent(1, p.entries, p.duration.unwrap_or(0.), p.duration.is_some())
                };
                (text, true, None)
            }
            ShelfLink::Collection(id) => {
                let c = catalog.collection(id)?;
                if !c.online {
                    (Facts::new(["Not available".to_owned()]), false, None)
                } else {
                    // While indexing, the extent grows as the tile shows the work.
                    let status = c.status.filter(|_| catalog.is_scanning(id));
                    let extent = if c.root.tracks == 0 && status.is_some() {
                        Facts::default()
                    } else {
                        Disc::extent(1, c.root.tracks, c.root.duration, status.is_none())
                    };
                    (extent, true, status)
                }
            }
        })
    }

    pub(crate) fn set_rows(&mut self, rows: Vec<Shelf>) {
        self.page = None;
        self.original = rows.into();
        self.project();
    }

    fn project(&mut self) {
        self.rows.clear();
        let Some((field, direction)) = self.sort() else {
            self.rows.extend(self.original.iter().cloned());
            return;
        };
        ordered_shelf(&self.original, field, direction, &mut self.rows);
    }

    fn column_field(&self, col: usize) -> Field {
        self.layout().fields().nth(col).unwrap_or(Field::Title)
    }

    fn update_order(table: &mut TableState<Self>, cx: &mut Context<TableState<Self>>) {
        if table.delegate().page.is_some() {
            if let Some(browser) = table.delegate().browser.clone() {
                cx.defer(move |cx| {
                    let _ = browser.update(cx, |b, cx| b.refresh_paged_shelf(cx));
                });
            }
            return;
        }
        let row_height = table.delegate().row_height();
        let key = |index| table.delegate().rows.get(index).map(Shelf::key);
        let selected = table.selected_row().and_then(key);
        let viewport = table
            .delegate()
            .held
            .clone()
            .unwrap_or_else(|| Viewport::capture(table, row_height, key));
        table.delegate_mut().project();
        let position = |key: &_| {
            table
                .delegate()
                .rows
                .iter()
                .position(|row| row.key() == *key)
        };
        let row = selected.as_ref().and_then(position);
        reselect(table, row, cx);
        viewport.restore_held(table, row_height, |d, key| {
            d.rows.iter().position(|row| row.key() == *key)
        });
    }

    fn row_playback(&self, row: &Shelf, cx: &App) -> Option<Playback> {
        let table = self.tracks.as_ref()?.upgrade()?;
        let tracks = table.read(cx).delegate();
        match row {
            Shelf::Disc(disc) => tracks.disc_playback(disc, cx),
            Shelf::Release(release) => release
                .discs
                .iter()
                .find_map(|disc| tracks.disc_playback(disc, cx)),
            Shelf::Link(..) | Shelf::Artist(_) => None,
        }
    }
}
impl Disc {
    pub(crate) fn cover_query(&self, view: View, revision: u64) -> Option<CoverQuery> {
        let subject = match &self.id {
            DiscRef::Library(member) => Subject::CatalogAlbum(*member),
            _ => Subject::Folder {
                track: self.tracks.first()?.as_ref().into(),
                cover: self.folder_cover.clone(),
            },
        };
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut evidence = DefaultHasher::new();
        (
            revision,
            &self.folder,
            &self.cue_image,
            self.release.as_ref().map(|m| (&m.key, m.number)),
        )
            .hash(&mut evidence);
        Some(CoverQuery {
            subject,
            view,
            revision: evidence.finish(),
        })
    }

    pub(crate) fn section_cover(
        &self,
        size: f32,
        listing: u64,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<(ThumbnailSource, Arc<RenderImage>)> {
        self.cover_query(View::Disc, listing)?
            .image(None, size, window, cx)
    }

    pub(crate) fn playlist_name(&self) -> String {
        self.release.as_ref().map_or_else(
            || self.title.clone(),
            |release| format!("{} · {}", release.title, self.disc_label()),
        )
    }

    /// What discs and tracks add up to: `2 discs`, `7 tracks`, `31:34`.
    pub fn extent(discs: usize, count: usize, duration: f64, duration_complete: bool) -> Facts {
        let mut facts = Facts::default();
        if discs > 1 {
            facts.push(format!("{discs} discs"));
        }
        facts.push(format!(
            "{count} {}",
            if count == 1 { "track" } else { "tracks" }
        ));
        if duration_complete && duration > 0. {
            facts.push(library::clock(duration));
        }
        facts
    }

    /// A group's heading in a track table, `row` being the table's row
    /// height. A release heading spans two rows and leads with its artwork,
    /// title and credit; a disc divider spans one and names a disc of a
    /// release. Neither depends on which track columns are shown.
    /// `title_x` is where the tracks' titles start, which a release page's
    /// disc label lines up with.
    pub(crate) fn heading(
        &self,
        section: &crate::browse::table::Section,
        row: f32,
        title_x: f32,
        art: Option<Arc<RenderImage>>,
        playback: AncestorPlayback,
        cx: &App,
    ) -> Div {
        use crate::ui::theme::size;
        let m = *materials(cx);
        let edge = heading_art(row);
        let block = gpui_kit::component::v_flex().w_full().flex_shrink_0();
        match section.kind {
            crate::browse::table::Heading::Album(totals) => {
                let (label, fit) = crate::ui::tooltips::fitted(self.release_title().to_owned());
                let region = fit.region();
                let mut credit = Facts::default();
                if let Some(artist) = self.album_artist() {
                    credit.push(artist);
                }
                if let Some(year) = self.heading_year {
                    credit.push(year.to_string());
                }
                block.child(
                    h_flex()
                        .relative()
                        .h(px(row * crate::browse::table::RELEASE_ROWS as f32))
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .px(px(size::INSET))
                        .gap(px(size::INSET))
                        .child(
                            playback
                                .on_artwork(crate::browse::table::cover_tile(edge, art, cx), cx),
                        )
                        .child(
                            gpui_kit::component::v_flex()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.))
                                .child(region)
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(size::text()))
                                        .text_color(playback.title_color(m.text, m.accent))
                                        .child(label),
                                )
                                .when(!credit.is_empty(), |d| {
                                    d.child(
                                        credit
                                            .separated(size::text_small())
                                            .run()
                                            .text_size(px(size::text_small()))
                                            .text_color(m.text_muted),
                                    )
                                }),
                        )
                        .child(
                            Self::extent(
                                totals.discs,
                                totals.count,
                                totals.duration,
                                totals.duration_complete,
                            )
                            .run()
                            .flex_shrink_0()
                            .text_size(px(size::text_small()))
                            .text_color(m.text_faint)
                            .font_features(crate::ui::theme::number_features()),
                        )
                        // The whole heading reveals a title cut short.
                        .child(
                            div()
                                .id("release-title-tooltip")
                                .absolute()
                                .inset_0()
                                .tooltip(crate::ui::tooltips::when_truncated(fit)),
                        ),
                )
            }
            crate::browse::table::Heading::Divider {
                grouped,
                count,
                duration,
            } => {
                let extent =
                    Self::extent(1, count, duration.unwrap_or_default(), duration.is_some())
                        .run()
                        .flex_shrink_0()
                        .text_size(px(size::text_small()))
                        .text_color(m.text_faint)
                        .font_features(crate::ui::theme::number_features());
                // An authored title or description follows the disc's number in
                // quieter type. It gives way first, and shows itself whole only
                // while it is cut short, over the disc's name and never past it:
                // not over the extent, nor into a neighboring panel.
                let mut region = None;
                let room = self
                    .release
                    .as_ref()
                    .map(|m| m.subtitle.clone())
                    .filter(|s| !s.is_empty())
                    .map_or_else(
                        || div().flex_1(),
                        |subtitle| {
                            let (text, fit) = crate::ui::tooltips::fitted(subtitle);
                            region = Some(fit.region());
                            div().flex_1().min_w_0().child(
                                div()
                                    .id("disc-subtitle")
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(size::text_small()))
                                    .text_color(m.text_muted)
                                    .child(text)
                                    .tooltip(crate::ui::tooltips::when_truncated(fit)),
                            )
                        },
                    );
                // The number, the title and the extent share one optical
                // center in the band, so the smaller type neither sinks below
                // the number nor floats above it.
                let line = |label: Div| {
                    let gap = px(size::GAP);
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(gap)
                        .child(
                            h_flex()
                                .relative()
                                .flex_1()
                                .min_w_0()
                                .items_center()
                                .gap(gap)
                                .children(region)
                                .child(label)
                                .child(room),
                        )
                        .child(extent)
                };
                block.child(if grouped {
                    // The compact divider keeps its disc icon until the disc
                    // is the most specific visible playback owner.
                    let leading = playback.marker(cx).map_or_else(
                        || {
                            icon_slot(
                                Icon::new(IconName::Disc3)
                                    .size(px(size::ICON_SMALL))
                                    .text_color(m.text_faint),
                            )
                        },
                        icon_slot,
                    );
                    h_flex()
                        .relative()
                        .h(px(row * section.span as f32))
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .pl(px(title_x.max(size::INSET + size::ICON + size::GAP)))
                        .pr(px(size::INSET))
                        .child(
                            div()
                                .absolute()
                                .left(px(size::INSET))
                                .top_0()
                                .bottom_0()
                                .flex()
                                .items_center()
                                .child(leading),
                        )
                        .child(line(
                            div()
                                .flex_shrink_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(size::text_small()))
                                .text_color(playback.title_color(m.text_muted, m.accent))
                                .child(self.disc_label()),
                        ))
                } else {
                    // A disc of a release page names itself where the titles
                    // start, centered in the compact band its table gives it.
                    // The space around the band, not a rule, separates it
                    // from the disc before.
                    h_flex()
                        .relative()
                        .h(px(row))
                        .w_full()
                        .min_w_0()
                        .items_center()
                        .pl(px(title_x))
                        .pr(px(size::INSET))
                        .children(playback.in_gutter(title_x - size::INSET - SLOT / 2., cx))
                        .child(line(
                            div()
                                .flex_shrink_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_size(px(size::title()))
                                .text_color(playback.title_color(m.text, m.accent))
                                .child(self.disc_label()),
                        ))
                })
            }
        }
    }
    pub(crate) fn label(&self, field: Field) -> String {
        let member = self.member_label();
        match field {
            Field::Title => match &member {
                Some((number, sub)) if !sub.is_empty() => format!("{number}: {sub}"),
                Some((number, _)) => number.clone(),
                None => self.title.clone(),
            },
            // A release names its year once, above its discs.
            Field::Year if member.is_none() => self.year.map(|v| v.to_string()).unwrap_or_default(),
            Field::Artist if member.is_none() => self.album_artist.clone().unwrap_or_default(),
            Field::Count => self.count.to_string(),
            Field::Length if self.duration_complete => library::clock(self.duration),
            Field::Format => self.format.clone(),
            Field::Path if member.is_some() => self
                .folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            Field::Path => self.folder.display().to_string(),
            _ => String::new(),
        }
    }
}
impl Release {
    pub(crate) fn label(&self, field: Field) -> String {
        match field {
            Field::Title => self.title.clone(),
            Field::Artist => self.album_artist.clone().unwrap_or_default(),
            Field::Year => self.year.map(|v| v.to_string()).unwrap_or_default(),
            Field::Count => self.count.to_string(),
            Field::Length if self.duration_complete => library::clock(self.duration),
            Field::Format => self.format.clone(),
            Field::Path => self.folder.display().to_string(),
            _ => String::new(),
        }
    }
}
impl Shelf {
    pub(crate) fn label(&self, field: Field) -> String {
        match self {
            Self::Disc(d) => d.label(field),
            Self::Release(r) => r.label(field),
            Self::Link(_, title) => title.clone(),
            Self::Artist(artist) => match field {
                Field::Count => artist.tracks.to_string(),
                _ => artist.name.clone(),
            },
        }
    }
}
/// The directory label of the Artists list.
pub const ARTIST: &str = "Artist";
/// The artwork of a release in the Releases list, beside two lines of text.
const SHELF_COVER: f32 = 44.;

pub(crate) fn shelf_order(parent: &Shelf, field: Field) -> (u64, String) {
    match field {
        Field::Year | Field::Count | Field::Length => {
            let (year, count, duration) = match parent {
                Shelf::Disc(d) => (d.year, d.count, d.duration),
                Shelf::Release(r) => (r.year, r.count, r.duration),
                Shelf::Link(..) => (None, 0, 0.),
                Shelf::Artist(artist) => (None, artist.tracks, 0.),
            };
            let number = match field {
                Field::Year => u64::from(year.unwrap_or(0)),
                Field::Count => count as u64,
                _ => duration.max(0.).to_bits(),
            };
            (number, String::new())
        }
        _ => (0, parent.label(field).to_lowercase()),
    }
}

fn ordered_shelf(source: &[Shelf], field: Field, direction: ColumnSort, output: &mut Vec<Shelf>) {
    output.extend_from_slice(source);
    output.sort_by_cached_key(|row| shelf_order(row, field));
    if direction == ColumnSort::Descending {
        output.reverse();
    }
}

impl TableColumns for Discs {
    fn layout(&self) -> &Layout {
        match self.directory_label {
            Some(ARTIST) => &self.artist_credit_layout,
            Some(_) => &self.directory_layout,
            None => &self.shelf_layout,
        }
    }
    fn layout_mut(&mut self) -> &mut Layout {
        match self.directory_label {
            Some(ARTIST) => &mut self.artist_credit_layout,
            Some(_) => &mut self.directory_layout,
            None => &mut self.shelf_layout,
        }
    }
    fn layout_context(&self) -> Option<ContextKind> {
        match self.directory_label {
            Some(ARTIST) => Some(ContextKind::Artists),
            Some(_) => None,
            None => Some(ContextKind::Shelf),
        }
    }
    fn saved_layout_mut(&mut self, context: Option<ContextKind>) -> &mut Layout {
        match context {
            Some(ContextKind::Artists) => &mut self.artist_credit_layout,
            Some(ContextKind::Shelf) => &mut self.shelf_layout,
            _ => &mut self.directory_layout,
        }
    }
    fn interaction(&self) -> &ColumnInteraction {
        &self.columns
    }
    fn interaction_mut(&mut self) -> &mut ColumnInteraction {
        &mut self.columns
    }
    fn browser(&self) -> Option<WeakEntity<crate::browse::browser::Browser>> {
        self.browser.clone()
    }
    fn sort(&self) -> Option<(Field, ColumnSort)> {
        self.sort.filter(|(field, _)| match self.directory_label {
            Some(ARTIST) => self.artist_credit_layout.has(*field),
            Some(_) => false,
            None => self.shelf_layout.has(*field),
        })
    }
    fn set_sort(
        table: &mut TableState<Self>,
        next: Option<(Field, ColumnSort)>,
        cx: &mut Context<TableState<Self>>,
    ) {
        table.delegate_mut().sort = next;
        Self::update_order(table, cx);
    }
    fn clear_sort_if_hidden(table: &mut TableState<Self>, cx: &mut Context<TableState<Self>>) {
        let shelf = table.delegate();
        if shelf.sort.is_some() && shelf.sort().is_none() && shelf.directory_label.is_none() {
            table.delegate_mut().sort = None;
            Self::update_order(table, cx);
        }
    }
    fn default_layout(&self) -> Layout {
        match self.directory_label {
            Some(ARTIST) => Layout::new(ContextKind::Artists),
            Some(_) => Layout::for_fields(&[Field::Title]),
            None => Layout::new(ContextKind::Shelf),
        }
    }
    fn available_fields(&self) -> &'static [Field] {
        match self.directory_label {
            Some(ARTIST) => ARTIST_CREDIT_FIELDS,
            Some(_) => &[Field::Title],
            None => SHELF_FIELDS,
        }
    }
    fn sortable_field(&self, field: Field) -> bool {
        match self.directory_label {
            Some(ARTIST) => ARTIST_CREDIT_FIELDS.contains(&field),
            Some(_) => false,
            None => true,
        }
    }
    fn column_label(&self, field: Field) -> &'static str {
        match field {
            Field::Title => self.directory_label.unwrap_or("Release"),
            Field::Artist => "Album Artist",
            Field::Path => "Folder",
            _ => field.label(),
        }
    }
    fn column_heading(&self, field: Field) -> &'static str {
        self.column_label(field)
    }
}

impl TableDelegate for Discs {
    fn columns_count(&self, _: &App) -> usize {
        self.layout().fields().len()
    }
    fn render_header(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        self.resize_header(cx)
    }
    fn rows_count(&self, _: &App) -> usize {
        self.page
            .as_ref()
            .map_or(self.rows.len(), |page| page.index.len)
    }
    fn column(&self, i: usize, _: &App) -> Column {
        self.table_column(i)
    }
    fn move_column(
        &mut self,
        from: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.move_table_column(from, to, window, cx);
    }
    fn render_th(
        &mut self,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        self.table_heading(ix, cx)
    }
    fn render_last_empty_col(
        &mut self,
        _: &mut Window,
        _: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        self.table_tail()
    }
    fn cell_label(&self, r: usize, c: usize, cx: &App) -> Option<SharedString> {
        let row = self.row(r)?;
        let field = self.column_field(c);
        let label = row.label(field);
        if field == Field::Title
            && let Some(playback) = self.row_playback(row, cx)
        {
            return Some(format!("{label} · {}", playback.label()).into());
        }
        Some(label.into())
    }
    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        h_flex()
            .size_full()
            .justify_center()
            .items_center()
            .px(px(12.))
            .text_size(px(crate::ui::theme::size::text()))
            .text_color(materials(cx).text_muted)
            .child(self.empty.clone())
    }
    fn visible_rows_changed(
        &mut self,
        visible: Range<usize>,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.request_shelf_page(visible, cx);
        if let Some(browser) = self.browser.clone() {
            cx.defer_in(window, move |_, _, cx| {
                let _ = browser.update(cx, |_, cx| cx.emit(crate::browse::browser::ViewChanged));
            });
        }
    }
    fn render_td(
        &mut self,
        r: usize,
        c: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let m = *materials(cx);
        let field = self.column_field(c);
        let cell = h_flex()
            .size_full()
            .min_w_0()
            .gap(px(10.))
            .text_size(px(crate::ui::theme::size::text()))
            .when(field.right_aligned(), |d| {
                d.justify_end()
                    .font_features(crate::ui::theme::number_features())
            })
            .text_color(if field == Field::Title {
                m.text
            } else {
                m.text_muted
            });
        let Some(row) = self.row(r) else {
            return cell;
        };
        let (first, view, artist, discs) = match row {
            Shelf::Disc(d) => (d, View::Release, d.album_artist.clone(), 1),
            Shelf::Release(rel) => (
                &rel.discs[0],
                View::Release,
                rel.album_artist.clone(),
                rel.discs.len(),
            ),
            Shelf::Link(link, title) => {
                let (link, title) = (*link, title.clone());
                let (detail, online, status) = self
                    .link_detail(link, cx)
                    .unwrap_or_else(|| (Facts::default(), true, None));
                let identity = if online {
                    crate::artwork::identity::browsing_tile(
                        link.subject(),
                        SHELF_COVER,
                        status,
                        window,
                        cx,
                    )
                } else {
                    crate::artwork::identity::unavailable(SHELF_COVER, cx)
                };
                return cell
                    .gap(px(crate::ui::theme::size::INSET))
                    .when(!online, |d| d.opacity(0.55))
                    .child(identity)
                    .child(
                        gpui_kit::component::v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(1.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(title),
                            )
                            .child(
                                detail
                                    .separated(crate::ui::theme::size::text_small())
                                    .run()
                                    .text_size(px(crate::ui::theme::size::text_small()))
                                    .text_color(m.text_muted)
                                    .font_features(crate::ui::theme::number_features()),
                            ),
                    );
            }
            Shelf::Artist(artist) => {
                if field != Field::Title {
                    return cell.child(div().truncate().child(row.label(field)));
                }
                let name = artist.name.clone();
                let releases = artist.releases;
                return cell
                    .child(
                        Icon::new(IconName::UserRound)
                            .size(px(16.))
                            .text_color(m.text_faint),
                    )
                    .child(
                        div()
                            .id(("artist-name", artist.id.0 as usize))
                            .truncate()
                            .child(name)
                            .tooltip(crate::ui::tooltips::text(if releases == 1 {
                                "1 associated release".to_owned()
                            } else {
                                format!("{releases} associated releases")
                            })),
                    );
            }
        };
        if field != Field::Title {
            // Names end in an ellipsis; a folder path keeps both ends.
            return cell.child(
                div()
                    .truncate()
                    .when(field == Field::Path, |d| d.text_ellipsis_middle())
                    .child(row.label(field)),
            );
        }
        // A release reads as one: its artwork, its title and, unless a
        // column already shows it, its credit beneath.
        let revision = self
            .tracks
            .as_ref()
            .and_then(|table| table.upgrade())
            .map_or(0, |table| {
                table.read(cx).delegate().cover_revision(first.root, cx)
            });
        let cover = first
            .cover_query(view, revision)
            .and_then(|query| query.image(None, SHELF_COVER, window, cx))
            .map(|(_, image)| image);
        let playback = AncestorPlayback::new(self.row_playback(row, cx), true);
        let mut second = Facts::default();
        if !self.layout().has(Field::Artist)
            && let Some(artist) = artist
        {
            second.push(artist);
        }
        if discs > 1 {
            second.push(format!("{discs} discs"));
        }
        let label = row.label(Field::Title);
        cell.gap(px(crate::ui::theme::size::INSET))
            .child(
                playback.on_artwork(crate::browse::table::cover_tile(SHELF_COVER, cover, cx), cx),
            )
            .child(
                gpui_kit::component::v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.))
                    .child(
                        div()
                            .id((
                                "disc-title",
                                crate::browse::table::stable_element_key(row.key()),
                            ))
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(playback.title_color(m.text, m.accent))
                            .map(|d| {
                                let (text, fit) = crate::ui::tooltips::fitted(label.clone());
                                d.child(text)
                                    .tooltip(crate::ui::tooltips::when_truncated(fit))
                            }),
                    )
                    .when(!second.is_empty(), |d| {
                        d.child(
                            second
                                .separated(crate::ui::theme::size::text_small())
                                .run()
                                .text_size(px(crate::ui::theme::size::text_small()))
                                .text_color(m.text_muted),
                        )
                    }),
            )
    }
    fn context_menu(
        &mut self,
        ix: usize,
        menu: gpui_kit::component::menu::PopupMenu,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> gpui_kit::component::menu::PopupMenu {
        let (Some(browser), Some(row)) = (self.browser.clone(), self.row(ix)) else {
            return menu;
        };
        match row {
            Shelf::Disc(d) => crate::browse::table::disc_menu(menu, d, browser, window, cx),
            Shelf::Release(r) => crate::browse::table::release_items(
                menu,
                r.key.clone(),
                r.title.clone(),
                r.discs.first().and_then(|d| d.root),
                browser,
                window,
                cx,
            ),
            Shelf::Link(..) | Shelf::Artist(_) => {
                let Some(location) = row.destination() else {
                    return menu;
                };
                let open = location.clone();
                let playlist = match row {
                    Shelf::Link(ShelfLink::Playlist(id), name) => Some((*id, name.clone())),
                    _ => None,
                };
                let collection = match row {
                    Shelf::Link(ShelfLink::Collection(id), name) => Some((*id, name.clone())),
                    _ => None,
                };
                let parts = browser.upgrade().map(|b| {
                    let b = b.read(cx);
                    (
                        b.catalog.clone(),
                        b.table.read(cx).delegate().player.clone(),
                    )
                });
                let menu = menu.item(
                    gpui_kit::component::menu::PopupMenuItem::new("Open").on_click(
                        move |_, window, cx| {
                            let _ = browser.update(cx, |b, cx| b.show(open.clone(), window, cx));
                        },
                    ),
                );
                let menu = match &self.router {
                    Some(router) => crate::browse::router::Destination::View(location)
                        .open_in_new_tab(menu, router.clone()),
                    None => menu,
                };
                use crate::browse::playlists::{playlist_editing, playlist_playback};
                match (playlist, collection, parts) {
                    (Some((id, name)), _, Some((catalog, player))) => {
                        let menu = playlist_playback(menu.separator(), id, catalog.clone(), player);
                        playlist_editing(menu.separator(), &name, id, catalog, window, cx)
                    }
                    (_, Some((id, name)), _) => menu.separator().item(
                        gpui_kit::component::menu::PopupMenuItem::new("Appearance…").on_click(
                            move |_, w, cx| {
                                crate::artwork::identity::Editor::open(
                                    library_core::store::Subject::Collection(id),
                                    name.clone().into(),
                                    w,
                                    cx,
                                )
                            },
                        ),
                    ),
                    _ => menu,
                }
            }
        }
    }
}

/// The artwork edge of a release heading in a table of `row` high rows.
pub(crate) fn heading_art(row: f32) -> f32 {
    (row * crate::browse::table::RELEASE_ROWS as f32 - 16.).clamp(40., 72.)
}

/// Whether tracks credit more than one artist: a compilation, which needs
/// its Artist column. `credit` is the release's album artist, if any.
pub fn credits_vary<'a>(credit: Option<&str>, artists: impl IntoIterator<Item = &'a str>) -> bool {
    let mut first = credit.map(|c| c.trim().to_lowercase());
    for artist in artists {
        let artist = artist.trim().to_lowercase();
        if artist.is_empty() {
            continue;
        }
        match &first {
            Some(credit) if *credit != artist => return true,
            Some(_) => {}
            None => first = Some(artist),
        }
    }
    false
}

/// Whether a folder track matches every search term. The same terms filter
/// library views in SQL; `mark` is only consulted for `rating:` and `liked:`.
pub fn matches(t: &Track, terms: &[Term], mark: impl Fn() -> Mark) -> bool {
    terms.iter().all(|term| term.matches(t, &mark))
}

#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod tests {
    use super::ViewPrefs;
    use std::path::Path;

    #[test]
    fn saved_release_layouts_round_trip() {
        for (saved, expected) in [
            (None, "automatic"),
            (Some("automatic"), "automatic"),
            (Some("single"), "single"),
        ] {
            let mut input = serde_json::json!({"grouped": true});
            if let Some(saved) = saved {
                input["release_layout"] = saved.into();
            }
            let prefs: ViewPrefs = serde_json::from_value(input).unwrap();
            assert!(prefs.grouped);
            assert_eq!(
                serde_json::to_value(prefs).unwrap()["release_layout"],
                expected
            );
        }
    }

    #[test]
    fn subfolder_choices_hold_inside_a_folder_only() {
        let mut prefs = ViewPrefs::default();
        let archive = Path::new(r"C:\Music\Archive");
        let disc = Path::new(r"C:\Music\Archive\1995\CD1");
        assert!(!prefs.includes_subfolders(archive));
        prefs.set_subfolders(archive, true);
        assert!(prefs.includes_subfolders(archive));
        assert!(prefs.includes_subfolders(Path::new(r"c:\music\archive\\")));
        assert!(prefs.includes_subfolders(disc));
        assert!(!prefs.includes_subfolders(Path::new(r"C:\Music")));
        assert!(!prefs.includes_subfolders(Path::new(r"C:\Music\Archive 2")));
        // An exception inside the collection, then the collection again.
        prefs.set_subfolders(disc, false);
        assert!(!prefs.includes_subfolders(disc));
        assert!(prefs.includes_subfolders(Path::new(r"C:\Music\Archive\1995")));
        prefs.set_subfolders(archive, true);
        assert!(prefs.includes_subfolders(disc));
        assert_eq!(prefs.subfolders.len(), 1);
        // Turning a folder back to itself leaves no rule behind.
        prefs.set_subfolders(archive, false);
        assert_eq!(prefs.subfolders.len(), 1);
        assert!(!prefs.includes_subfolders(disc));
    }
    #[test]
    fn a_presentation_preference_round_trips_independently_of_folder_scope() {
        let prefs: ViewPrefs = serde_json::from_str(r#"{"mode":"releases"}"#).unwrap();
        assert_eq!(prefs.mode, super::ViewMode::Releases);
        assert!(!prefs.includes_subfolders(Path::new(r"C:\Users\Me\Music")));
        let again: ViewPrefs =
            serde_json::from_str(&serde_json::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(again.mode, super::ViewMode::Releases);
        assert!(again.subfolders.is_empty());
    }
}

#[cfg(test)]
mod release_tests {
    use crate::catalog::discs::Shelf;
    use library_core::library::Track;
    use std::{path::Path, sync::Arc};

    fn track(path: &str, album: &str) -> Arc<Track> {
        let mut t = Track::file(Path::new(path).into());
        t.album = album.into();
        Arc::new(t)
    }

    #[test]
    fn a_page_is_a_compilation_only_when_its_tracks_credit_other_artists() {
        use super::credits_vary;
        assert!(!credits_vary(
            Some("Aurora Fields"),
            ["Aurora Fields", " aurora fields", ""]
        ));
        assert!(!credits_vary(None, ["Solo", "Solo"]));
        assert!(credits_vary(Some("Various"), ["DJ Paul", "Predator"]));
        assert!(credits_vary(None, ["Kestrel Park", "Mona Vale"]));
        assert!(credits_vary(
            Some("Aurora Fields"),
            ["Aurora Fields", "Aurora Fields feat. Orla"]
        ));
    }
    #[test]
    fn folder_disc_compares_encodings_inside_the_same_container() {
        let mut tracks = [track("One.m4a", "Set"), track("Two.m4a", "Set")];
        for track in &mut tracks {
            Arc::make_mut(track).detected_format = Some("ALAC".into());
        }
        let format = |tracks: &[Arc<Track>]| {
            crate::catalog::discs::group(tracks, Path::new(""))[0]
                .format()
                .to_owned()
        };
        assert_eq!(format(&tracks), "ALAC");
        Arc::make_mut(&mut tracks[1]).detected_format = Some("AAC".into());
        assert_eq!(format(&tracks), "Mixed");
    }

    #[test]
    fn overview_keeps_release_order_and_owns_both_discs() {
        // Discovery or a year typo can put the second disc first.
        let rows = [
            track(r"M:\Live\CD2\a.wav", "Live (CD2)"),
            track(r"M:\Single\a.wav", "Single"),
            track(r"M:\Live\CD1\a.wav", "Live (CD1)"),
        ];
        let discs = crate::catalog::discs::group(&rows, Path::new(r"M:\"));
        assert_eq!(discs.len(), 3);
        let mut shelf = crate::catalog::discs::releases(discs);
        let labels: Vec<String> = shelf
            .iter()
            .map(|r| match r {
                Shelf::Release(r) => format!("release {} {}", r.title, r.discs.len()),
                Shelf::Link(_, title) => title.clone(),
                Shelf::Artist(artist) => artist.name.clone(),
                Shelf::Disc(d) => match d.member_label() {
                    Some((n, _)) => n,
                    None => d.title.clone(),
                },
            })
            .collect();
        assert_eq!(labels, ["Single", "release Live 2"]);
        // Put the standalone album after the two-disc release. It must sort independently.
        shelf.reverse();
        let mut sorted = Vec::new();
        super::ordered_shelf(
            &shelf,
            crate::browse::table::Field::Title,
            gpui_kit::component::table::ColumnSort::Descending,
            &mut sorted,
        );
        assert_eq!(
            sorted.iter().map(Shelf::key).collect::<Vec<_>>(),
            [1, 0].map(|i| shelf[i].key())
        );
        let discs = shelf.iter().filter(|r| matches!(r, Shelf::Disc(_))).count();
        assert_eq!(discs, 1);
    }
}
