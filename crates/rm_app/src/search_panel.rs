//! Aba "Pesquisar" unificada: coordenadas (`DD`, `GMS`, `UTM`), "Meus Lugares" e busca online (`Nominatim`/`Photon`).

use crate::parse_coord::{CoordInputKind, ParsedCoord, parse_coord_query};
use crate::strings;
use crate::theme::Palette;
use egui::{ComboBox, CornerRadius, Frame, Key, Margin, RichText, Stroke, TextEdit, vec2};
use egui_phosphor::regular as icons;
use rm_core::{FeatureId, LayerId, LocalSearchHit, WorkspaceState, search_workspace};
use rm_crs::{CoordFormat, LonLat, format_lonlat};
use rm_tiles::{ConnectivityMode, GeocodeProvider, GeocodeResult, TileManager};

const LOCAL_SEARCH_LIMIT: usize = 25;

/// Ação solicitada pela aba "Pesquisar" para o aplicativo principal.
#[derive(Debug, Clone, PartialEq)]
pub enum SearchAction {
    None,
    FlyTo {
        lonlat: LonLat,
        zoom: f64,
        bounds: Option<[f64; 4]>,
    },
    SelectAndZoomFeature {
        layer_id: LayerId,
        feature_id: FeatureId,
    },
    CreatePlacemark {
        name: String,
        lonlat: LonLat,
        description: String,
    },
}

/// Estado persistente da aba de pesquisa.
#[derive(Debug)]
pub struct SearchPanelState {
    pub query: String,
    pub provider: GeocodeProvider,
    pub loading: bool,
    pub last_online_query: String,
    pub last_online_provider: GeocodeProvider,
    pub online_results: Option<Result<Vec<GeocodeResult>, String>>,
    pub from_cache: bool,
}

impl Default for SearchPanelState {
    fn default() -> Self {
        Self {
            query: String::new(),
            provider: GeocodeProvider::Nominatim,
            loading: false,
            last_online_query: String::new(),
            last_online_provider: GeocodeProvider::Nominatim,
            online_results: None,
            from_cache: false,
        }
    }
}

impl SearchPanelState {
    /// Atualiza os resultados da busca online quando o `TileManager` responde.
    pub fn apply_geocode_event(
        &mut self,
        query: String,
        provider: GeocodeProvider,
        results: Result<Vec<GeocodeResult>, String>,
        from_cache: bool,
    ) {
        if query.trim() == self.last_online_query.trim() && provider == self.last_online_provider {
            self.loading = false;
        }
        self.last_online_query = query;
        self.last_online_provider = provider;
        self.online_results = Some(results);
        self.from_cache = from_cache;
    }

    /// Dispara a busca para a consulta atual (usado por Enter/botão ou testes).
    pub fn submit_search(&mut self, tile_manager: Option<&TileManager>) -> SearchAction {
        let trimmed = self.query.trim().to_owned();
        if trimmed.is_empty() {
            return SearchAction::None;
        }
        if let Some(parsed) = parse_coord_query(&trimmed) {
            return SearchAction::FlyTo {
                lonlat: parsed.lonlat,
                zoom: 14.0,
                bounds: None,
            };
        }
        self.request_online_geocode(&trimmed, tile_manager);
        SearchAction::None
    }

    fn request_online_geocode(&mut self, query: &str, tile_manager: Option<&TileManager>) {
        query.clone_into(&mut self.last_online_query);
        self.last_online_provider = self.provider;
        if let Some(mgr) = tile_manager {
            self.loading = true;
            mgr.geocode_search(query, self.provider);
        } else {
            self.loading = false;
        }
    }
}

/// Renderiza toda a aba "Pesquisar" da barra lateral.
pub fn show_search_tab(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut SearchPanelState,
    workspace: &WorkspaceState,
    coord_format: CoordFormat,
    connectivity: ConnectivityMode,
    tile_manager: Option<&TileManager>,
) -> SearchAction {
    let mut action = SearchAction::None;

    let submitted = draw_search_input_bar(ui, state);
    if submitted {
        action = state.submit_search(tile_manager);
    }

    ui.add_space(6.0);
    draw_provider_selector(ui, palette, state);
    ui.add_space(8.0);

    let trimmed = state.query.trim().to_owned();
    if trimmed.is_empty() {
        ui.label(
            RichText::new(strings::SEARCH_EMPTY)
                .small()
                .color(palette.muted),
        );
        return action;
    }

    if let Some(parsed) = parse_coord_query(&trimmed) {
        draw_coord_section(ui, palette, &parsed, coord_format, &mut action);
        ui.add_space(8.0);
    }

    let local_hits = search_workspace(workspace, &trimmed, LOCAL_SEARCH_LIMIT);
    draw_local_section(ui, palette, &local_hits, &mut action);

    ui.add_space(8.0);
    draw_online_section(
        ui,
        palette,
        state,
        &trimmed,
        connectivity,
        tile_manager,
        &mut action,
    );

    action
}

fn draw_search_input_bar(ui: &mut egui::Ui, state: &mut SearchPanelState) -> bool {
    let mut submitted = false;
    ui.horizontal(|ui| {
        let input_w = (ui.available_width() - 96.0).max(90.0);
        let edit = ui.add_sized(
            vec2(input_w, 28.0),
            TextEdit::singleline(&mut state.query).hint_text(strings::SEARCH_HINT),
        );
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        let clicked = ui
            .add_sized(
                vec2(88.0, 28.0),
                egui::Button::new(format!(
                    "{} {}",
                    icons::MAGNIFYING_GLASS,
                    strings::SEARCH_BUTTON
                )),
            )
            .clicked();
        submitted = enter || clicked;
    });
    submitted
}

fn draw_provider_selector(ui: &mut egui::Ui, palette: &Palette, state: &mut SearchPanelState) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(strings::SEARCH_ONLINE_PROVIDER)
                .small()
                .color(palette.muted),
        );
        ComboBox::from_id_salt("rm_search_provider_combo")
            .selected_text(state.provider.label())
            .width(155.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    &mut state.provider,
                    GeocodeProvider::Nominatim,
                    strings::SEARCH_PROVIDER_NOMINATIM,
                );
                ui.selectable_value(
                    &mut state.provider,
                    GeocodeProvider::Photon,
                    strings::SEARCH_PROVIDER_PHOTON,
                );
            });
    });
}

fn draw_coord_section(
    ui: &mut egui::Ui,
    palette: &Palette,
    parsed: &ParsedCoord,
    coord_format: CoordFormat,
    action: &mut SearchAction,
) {
    let kind_label = coord_kind_label(parsed.kind);
    let formatted = format_lonlat(parsed.lonlat, coord_format);

    Frame::new()
        .fill(palette.faint)
        .stroke(Stroke::new(1.0, palette.accent.gamma_multiply(0.65)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "{} {}",
                    icons::COMPASS,
                    strings::SEARCH_COORD_FOUND
                ))
                .small()
                .strong(),
            );
            ui.label(
                RichText::new(format!(
                    "{}: {kind_label}",
                    strings::SEARCH_COORD_FORMAT_LABEL
                ))
                .small()
                .color(palette.muted),
            );
            ui.label(RichText::new(&formatted).monospace().small());
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .small_button(format!(
                        "{} {}",
                        icons::NAVIGATION_ARROW,
                        strings::SEARCH_GO_TO
                    ))
                    .clicked()
                {
                    *action = SearchAction::FlyTo {
                        lonlat: parsed.lonlat,
                        zoom: 14.0,
                        bounds: None,
                    };
                }
                if ui
                    .small_button(format!(
                        "{} {}",
                        icons::MAP_PIN,
                        strings::SEARCH_SAVE_PLACEMARK
                    ))
                    .clicked()
                {
                    *action = SearchAction::CreatePlacemark {
                        name: formatted,
                        lonlat: parsed.lonlat,
                        description: format!("{} — {kind_label}", strings::SEARCH_COORD_FOUND),
                    };
                }
            });
        });
}

fn draw_local_section(
    ui: &mut egui::Ui,
    palette: &Palette,
    hits: &[LocalSearchHit],
    action: &mut SearchAction,
) {
    ui.label(
        RichText::new(format!(
            "{} {} ({})",
            icons::TREE_STRUCTURE,
            strings::SEARCH_LOCAL_SECTION,
            hits.len()
        ))
        .small()
        .strong(),
    );
    ui.add_space(3.0);

    if hits.is_empty() {
        ui.label(
            RichText::new(strings::SEARCH_LOCAL_EMPTY)
                .small()
                .color(palette.muted),
        );
        return;
    }

    for hit in hits {
        let resp = Frame::new()
            .fill(palette.faint)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&hit.feature_name).small().strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(&hit.layer_name).small().color(palette.muted));
                    });
                });
                if !hit.snippet.trim().is_empty() && hit.snippet != hit.layer_name {
                    ui.label(RichText::new(&hit.snippet).small().color(palette.muted));
                }
            })
            .response
            .interact(egui::Sense::click());

        if resp.clicked() {
            *action = SearchAction::SelectAndZoomFeature {
                layer_id: hit.layer_id,
                feature_id: hit.feature_id,
            };
        }
        ui.add_space(3.0);
    }
}

fn draw_online_section(
    ui: &mut egui::Ui,
    palette: &Palette,
    state: &mut SearchPanelState,
    trimmed_query: &str,
    connectivity: ConnectivityMode,
    tile_manager: Option<&TileManager>,
    action: &mut SearchAction,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "{} {}",
                icons::GLOBE_HEMISPHERE_WEST,
                strings::SEARCH_ONLINE_SECTION
            ))
            .small()
            .strong(),
        );
        if state.from_cache && state.online_results.as_ref().is_some_and(Result::is_ok) {
            ui.label(
                RichText::new(format!("[{}]", strings::SEARCH_ONLINE_CACHED))
                    .small()
                    .color(palette.accent),
            );
        }
    });

    if connectivity != ConnectivityMode::Online
        && state.from_cache
        && state.online_results.as_ref().is_some_and(Result::is_ok)
    {
        ui.label(
            RichText::new(strings::SEARCH_OFFLINE_CACHED_NOTICE)
                .small()
                .color(ui.visuals().warn_fg_color),
        );
    }

    ui.add_space(3.0);

    if state.loading {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(13.0));
            ui.label(
                RichText::new(strings::SEARCH_ONLINE_LOADING)
                    .small()
                    .color(palette.muted),
            );
        });
    } else if let Some(res) = &state.online_results {
        match res {
            Err(err) => {
                ui.label(RichText::new(err).small().color(ui.visuals().warn_fg_color));
            }
            Ok(list) if list.is_empty() => {
                ui.label(
                    RichText::new(strings::SEARCH_ONLINE_EMPTY)
                        .small()
                        .color(palette.muted),
                );
            }
            Ok(list) => {
                for item in list {
                    draw_geocode_result_card(ui, palette, item, action);
                    ui.add_space(4.0);
                }
            }
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(strings::SEARCH_ONLINE_HINT)
                    .small()
                    .color(palette.muted),
            );
            if ui.small_button(strings::SEARCH_BUTTON).clicked() {
                state.request_online_geocode(trimmed_query, tile_manager);
            }
        });
    }

    ui.add_space(4.0);
    ui.label(
        RichText::new(state.provider.attribution())
            .small()
            .color(palette.muted),
    );
}

fn draw_geocode_result_card(
    ui: &mut egui::Ui,
    palette: &Palette,
    item: &GeocodeResult,
    action: &mut SearchAction,
) {
    Frame::new()
        .fill(palette.faint)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(7))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(RichText::new(&item.display_name).small().strong());
            if !item.subtitle.trim().is_empty() {
                ui.label(RichText::new(&item.subtitle).small().color(palette.muted));
            }
            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                let lonlat = LonLat::new(item.lon, item.lat);
                if ui
                    .small_button(format!(
                        "{} {}",
                        icons::NAVIGATION_ARROW,
                        strings::SEARCH_GO_TO
                    ))
                    .clicked()
                {
                    *action = SearchAction::FlyTo {
                        lonlat,
                        zoom: 14.0,
                        bounds: item.bounds,
                    };
                }
                if ui
                    .small_button(format!(
                        "{} {}",
                        icons::MAP_PIN,
                        strings::SEARCH_SAVE_PLACEMARK
                    ))
                    .clicked()
                {
                    *action = SearchAction::CreatePlacemark {
                        name: item.display_name.clone(),
                        lonlat,
                        description: item.subtitle.clone(),
                    };
                }
            });
        });
}

const fn coord_kind_label(kind: CoordInputKind) -> &'static str {
    match kind {
        CoordInputKind::DecimalDegrees => strings::SEARCH_COORD_DD,
        CoordInputKind::Dms => strings::SEARCH_COORD_DMS,
        CoordInputKind::Utm => strings::SEARCH_COORD_UTM,
    }
}
