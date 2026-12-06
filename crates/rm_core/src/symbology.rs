//! Simbologia temática (única, categorizada, graduada) e configuração de rótulos.

use crate::model::{AttrValue, Feature, VectorLayer};
use crate::style::{ColorRgba, LayerStyle};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// Campo especial que referencia o nome da feição (`Feature::name`) nos rótulos.
pub const LABEL_FIELD_NAME: &str = "__name__";

const MAX_CATEGORIES: usize = 64;
const GRADUATED_FILL_ALPHA: u8 = 140;

/// Rampa de cores para classificação graduada.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ColorRamp {
    #[default]
    Viridis,
    YlOrRd,
    Blues,
    Greens,
    RdYlGn,
}

impl ColorRamp {
    /// Todas as rampas disponíveis na interface.
    pub const ALL: [Self; 5] = [
        Self::Viridis,
        Self::YlOrRd,
        Self::Blues,
        Self::Greens,
        Self::RdYlGn,
    ];

    /// Rótulo em português para exibição na UI.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Viridis => "Viridis",
            Self::YlOrRd => "Amarelo-Laranja-Vermelho",
            Self::Blues => "Azuis",
            Self::Greens => "Verdes",
            Self::RdYlGn => "Vermelho-Amarelo-Verde",
        }
    }

    /// Interpola uma cor sólida ao longo da rampa para `t` em `[0.0, 1.0]`.
    #[must_use]
    pub fn sample(&self, t: f32) -> ColorRgba {
        let stops: &[[u8; 3]] = match self {
            Self::Viridis => &[
                [68, 1, 84],
                [59, 82, 139],
                [33, 145, 140],
                [94, 201, 98],
                [253, 231, 37],
            ],
            Self::YlOrRd => &[
                [255, 255, 178],
                [254, 204, 92],
                [253, 141, 60],
                [240, 59, 32],
                [189, 0, 38],
            ],
            Self::Blues => &[
                [239, 243, 255],
                [189, 215, 231],
                [107, 174, 214],
                [49, 130, 189],
                [8, 81, 156],
            ],
            Self::Greens => &[
                [237, 248, 233],
                [186, 228, 179],
                [116, 196, 118],
                [49, 163, 84],
                [0, 109, 44],
            ],
            Self::RdYlGn => &[
                [215, 25, 28],
                [253, 174, 97],
                [255, 255, 191],
                [166, 217, 106],
                [26, 150, 65],
            ],
        };

        let t = t.clamp(0.0, 1.0);
        let segments = stops.len() - 1;
        #[allow(clippy::cast_precision_loss)]
        let scaled = t * (segments as f32);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let idx = (scaled.floor() as usize).min(segments - 1);
        #[allow(clippy::cast_precision_loss)]
        let local_t = (scaled - (idx as f32)).clamp(0.0, 1.0);

        let a = stops[idx];
        let b = stops[idx + 1];
        ColorRgba::from_rgb(
            lerp_u8(a[0], b[0], local_t),
            lerp_u8(a[1], b[1], local_t),
            lerp_u8(a[2], b[2], local_t),
        )
    }

    /// Gera um `LayerStyle` com contorno e preenchimento translúcido derivados de `sample(t)`.
    #[must_use]
    pub fn style_for_t(&self, t: f32, base_style: LayerStyle) -> LayerStyle {
        let color = self.sample(t);
        LayerStyle {
            stroke_color: color,
            stroke_width_px: base_style.stroke_width_px,
            fill_color: color.with_alpha(GRADUATED_FILL_ALPHA),
            point_color: color,
            point_radius_px: base_style.point_radius_px,
            point_stroke_color: base_style.point_stroke_color,
        }
    }
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    let fa = f32::from(a);
    let fb = f32::from(b);
    (fa + (fb - fa) * t).round().clamp(0.0, 255.0) as u8
}

/// Método estatístico para divisão em classes graduadas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ClassificationMethod {
    EqualInterval,
    Quantile,
    #[default]
    Jenks,
}

impl ClassificationMethod {
    /// Todos os métodos disponíveis para seleção na UI.
    pub const ALL: [Self; 3] = [Self::EqualInterval, Self::Quantile, Self::Jenks];

    /// Rótulo em português para exibição na UI.
    #[must_use]
    pub const fn label(&self) -> &'static str {
        match self {
            Self::EqualInterval => "Intervalos Iguais",
            Self::Quantile => "Quantis",
            Self::Jenks => "Quebras Naturais (Jenks)",
        }
    }
}

/// Regra de estilo para um valor discreto em simbologia categorizada.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CategoryRule {
    pub value: String,
    pub label: String,
    pub style: LayerStyle,
}

/// Classe numérica em simbologia graduada (`[min, max]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraduatedClass {
    pub min: f64,
    pub max: f64,
    pub label: String,
    pub style: LayerStyle,
}

/// Estratégia de simbologia aplicada às feições de uma camada vetorial.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub enum Symbology {
    /// Todas as feições usam o estilo único da camada (`layer.style`).
    #[default]
    Single,
    /// Estilo escolhido pelo valor textual de um campo de atributo.
    Categorized {
        field: String,
        categories: Vec<CategoryRule>,
        default_style: LayerStyle,
    },
    /// Estilo escolhido pela faixa numérica de um campo de atributo.
    Graduated {
        field: String,
        method: ClassificationMethod,
        ramp: ColorRamp,
        classes: Vec<GraduatedClass>,
        default_style: LayerStyle,
    },
}

impl Symbology {
    /// Resolve o estilo efetivo para `feat` (desconsiderando `feat.style_override`).
    #[must_use]
    pub fn resolve_style(&self, feat: &Feature, base_style: LayerStyle) -> LayerStyle {
        match self {
            Self::Single => base_style,
            Self::Categorized {
                field,
                categories,
                default_style,
            } => {
                let Some(val) = feature_category_value(feat, field) else {
                    return *default_style;
                };
                categories
                    .iter()
                    .find(|rule| rule.value == val)
                    .map_or(*default_style, |rule| rule.style)
            }
            Self::Graduated {
                field,
                classes,
                default_style,
                ..
            } => {
                let Some(val) = feature_numeric_value(feat, field) else {
                    return *default_style;
                };
                match_graduated_class(classes, val).map_or(*default_style, |cls| cls.style)
            }
        }
    }
}

fn match_graduated_class(classes: &[GraduatedClass], value: f64) -> Option<&GraduatedClass> {
    for (idx, cls) in classes.iter().enumerate() {
        let shares_upper = classes
            .get(idx + 1)
            .is_some_and(|next| next.min <= cls.max && cls.min < cls.max);
        let in_range = if shares_upper {
            value >= cls.min && value < cls.max
        } else {
            value >= cls.min && value <= cls.max
        };
        if in_range {
            return Some(cls);
        }
    }
    None
}

/// Configuração de rótulos de texto exibidos sobre as feições no mapa.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LabelConfig {
    pub enabled: bool,
    pub field: String,
    pub font_size_px: f32,
    pub text_color: ColorRgba,
    pub halo_color: ColorRgba,
    pub min_zoom: f64,
}

impl Default for LabelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            field: LABEL_FIELD_NAME.to_owned(),
            font_size_px: 12.0,
            text_color: ColorRgba::from_rgb(15, 23, 42),
            halo_color: ColorRgba::from_rgba(255, 255, 255, 230),
            min_zoom: 0.0,
        }
    }
}

/// Extrai o valor categórico de `feat` para `field` (suporta `LABEL_FIELD_NAME` e atributos).
#[must_use]
pub fn feature_category_value(feat: &Feature, field: &str) -> Option<String> {
    if field == LABEL_FIELD_NAME {
        let trimmed = feat.name.trim();
        return (!trimmed.is_empty()).then(|| trimmed.to_owned());
    }
    let attr = feat.attributes.get(field)?;
    match attr {
        AttrValue::Null => None,
        AttrValue::Bool(b) => Some(if *b { "Sim" } else { "Não" }.to_owned()),
        AttrValue::Int(i) => Some(i.to_string()),
        AttrValue::Float(f) => f.is_finite().then(|| format_compact_number(*f)),
        AttrValue::Text(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_owned())
        }
    }
}

/// Extrai um valor numérico finito de `feat` para `field`, aceitando inteiros, reais e texto.
#[must_use]
#[allow(clippy::cast_precision_loss)]
pub fn feature_numeric_value(feat: &Feature, field: &str) -> Option<f64> {
    let attr = feat.attributes.get(field)?;
    match attr {
        AttrValue::Int(i) => Some(*i as f64),
        AttrValue::Float(f) => f.is_finite().then_some(*f),
        AttrValue::Text(s) => {
            let normalized = s.trim().replace(',', ".");
            normalized.parse::<f64>().ok().filter(|v| v.is_finite())
        }
        AttrValue::Bool(_) | AttrValue::Null => None,
    }
}

/// Gera regras categorizadas para os valores únicos ordenados de `field` em `layer`.
#[must_use]
pub fn classify_categorized(layer: &VectorLayer, field: &str) -> Vec<CategoryRule> {
    let mut unique = BTreeSet::new();
    for feat in &layer.features {
        if let Some(val) = feature_category_value(feat, field) {
            unique.insert(val);
        }
    }
    unique
        .into_iter()
        .take(MAX_CATEGORIES)
        .enumerate()
        .map(|(idx, val)| CategoryRule {
            label: val.clone(),
            value: val,
            style: LayerStyle::preset_for_index(idx),
        })
        .collect()
}

/// Gera classes graduadas (`2..=9`) por Intervalos Iguais, Quantis ou Quebras Naturais de Fisher-Jenks.
#[must_use]
pub fn classify_graduated(
    layer: &VectorLayer,
    field: &str,
    method: ClassificationMethod,
    num_classes: usize,
    ramp: ColorRamp,
    base_style: LayerStyle,
) -> Vec<GraduatedClass> {
    let mut values: Vec<f64> = layer
        .features
        .iter()
        .filter_map(|f| feature_numeric_value(f, field))
        .collect();
    if values.is_empty() {
        return Vec::new();
    }
    values.sort_by(f64::total_cmp);

    let min_val = values[0];
    let max_val = values[values.len() - 1];
    if (max_val - min_val).abs() <= f64::EPSILON {
        return vec![GraduatedClass {
            min: min_val,
            max: max_val,
            label: format_range_label(min_val, max_val),
            style: ramp.style_for_t(0.5, base_style),
        }];
    }

    let k = num_classes.clamp(2, 9);
    let ranges = match method {
        ClassificationMethod::EqualInterval => equal_interval_ranges(min_val, max_val, k),
        ClassificationMethod::Quantile => quantile_ranges(&values, k),
        ClassificationMethod::Jenks => jenks_ranges(&values, k),
    };

    let count = ranges.len();
    ranges
        .into_iter()
        .enumerate()
        .map(|(idx, (c_min, c_max))| {
            #[allow(clippy::cast_precision_loss)]
            let t = if count <= 1 {
                0.5
            } else {
                (idx as f32) / ((count - 1) as f32)
            };
            GraduatedClass {
                min: c_min,
                max: c_max,
                label: format_range_label(c_min, c_max),
                style: ramp.style_for_t(t, base_style),
            }
        })
        .collect()
}

#[allow(clippy::cast_precision_loss)]
fn equal_interval_ranges(min_val: f64, max_val: f64, k: usize) -> Vec<(f64, f64)> {
    let step = (max_val - min_val) / (k as f64);
    (0..k)
        .map(|i| {
            let lo = min_val + step * (i as f64);
            let hi = if i + 1 == k {
                max_val
            } else {
                min_val + step * ((i + 1) as f64)
            };
            (lo, hi)
        })
        .collect()
}

fn quantile_ranges(sorted: &[f64], k: usize) -> Vec<(f64, f64)> {
    let n = sorted.len();
    let eff_k = k.min(n);
    if eff_k < 2 {
        return vec![(sorted[0], sorted[n - 1])];
    }

    let mut ranges = Vec::with_capacity(eff_k);
    for i in 0..eff_k {
        let start_idx = (i * n) / eff_k;
        let hi = if i + 1 == eff_k {
            sorted[n - 1]
        } else {
            let next_start = ((i + 1) * n) / eff_k;
            sorted[next_start]
        };
        let lo = sorted[start_idx];
        ranges.push((lo, hi));
    }
    ranges
}

fn jenks_ranges(sorted: &[f64], k: usize) -> Vec<(f64, f64)> {
    // Agrupa valores idênticos com seu peso para reduzir complexidade e manter exatidão matemática.
    let mut grouped: Vec<(f64, f64)> = Vec::new();
    for &v in sorted {
        if let Some((last_v, weight)) = grouped.last_mut()
            && (*last_v - v).abs() <= f64::EPSILON
        {
            *weight += 1.0;
        } else {
            grouped.push((v, 1.0));
        }
    }

    let m = grouped.len();
    let eff_k = k.min(m);
    if eff_k < 2 {
        return vec![(grouped[0].0, grouped[m - 1].0)];
    }

    let starts = solve_jenks_dp(&grouped, eff_k);
    let mut ranges = Vec::with_capacity(eff_k);
    for c in 0..eff_k {
        let s = starts[c];
        let e = if c + 1 == eff_k {
            m - 1
        } else {
            starts[c + 1] - 1
        };
        ranges.push((grouped[s].0, grouped[e].0));
    }
    ranges
}

struct JenksPrefix {
    w: Vec<f64>,
    wd: Vec<f64>,
    wd2: Vec<f64>,
}

impl JenksPrefix {
    fn new(grouped: &[(f64, f64)]) -> Self {
        let m = grouped.len();
        let origin = grouped[0].0;
        let mut w = Vec::with_capacity(m + 1);
        let mut wd = Vec::with_capacity(m + 1);
        let mut wd2 = Vec::with_capacity(m + 1);
        w.push(0.0);
        wd.push(0.0);
        wd2.push(0.0);

        let mut acc_w = 0.0;
        let mut acc_wd = 0.0;
        let mut acc_wd2 = 0.0;
        for &(val, weight) in grouped {
            let d = val - origin;
            acc_w += weight;
            acc_wd += weight * d;
            acc_wd2 += weight * d * d;
            w.push(acc_w);
            wd.push(acc_wd);
            wd2.push(acc_wd2);
        }
        Self { w, wd, wd2 }
    }

    fn ssd(&self, j: usize, i: usize) -> f64 {
        let total_w = self.w[i + 1] - self.w[j];
        if total_w <= 0.0 {
            return 0.0;
        }
        let sum = self.wd[i + 1] - self.wd[j];
        let sum2 = self.wd2[i + 1] - self.wd2[j];
        (sum2 - (sum * sum) / total_w).max(0.0)
    }
}

fn solve_jenks_dp(grouped: &[(f64, f64)], k: usize) -> Vec<usize> {
    let m = grouped.len();
    let prefix = JenksPrefix::new(grouped);

    let mut dp_prev: Vec<f64> = (0..m).map(|i| prefix.ssd(0, i)).collect();
    let mut dp_curr = vec![0.0_f64; m];
    let mut backtrack = vec![vec![0usize; m]; k];

    for (c, row) in backtrack.iter_mut().enumerate().take(k).skip(1) {
        fill_jenks_row(&prefix, c, &dp_prev, &mut dp_curr, row, c, m - 1, c, m - 1);
        std::mem::swap(&mut dp_prev, &mut dp_curr);
    }

    let mut starts = vec![0usize; k];
    let mut end_idx = m - 1;
    for c in (1..k).rev() {
        let split = backtrack[c][end_idx];
        starts[c] = split;
        end_idx = split.saturating_sub(1);
    }
    starts
}

#[allow(clippy::too_many_arguments)]
fn fill_jenks_row(
    prefix: &JenksPrefix,
    min_j: usize,
    dp_prev: &[f64],
    dp_curr: &mut [f64],
    split_out: &mut [usize],
    i_lo: usize,
    i_hi: usize,
    j_lo: usize,
    j_hi: usize,
) {
    if i_lo > i_hi {
        return;
    }
    let i_mid = i_lo + (i_hi - i_lo) / 2;
    let upper_j = j_hi.min(i_mid);
    let lower_j = j_lo.max(min_j);

    let mut best_j = lower_j;
    let mut best_cost = f64::INFINITY;
    for j in lower_j..=upper_j {
        let cost = dp_prev[j - 1] + prefix.ssd(j, i_mid);
        if cost < best_cost {
            best_cost = cost;
            best_j = j;
        }
    }
    dp_curr[i_mid] = best_cost;
    split_out[i_mid] = best_j;

    if i_mid > i_lo {
        fill_jenks_row(
            prefix,
            min_j,
            dp_prev,
            dp_curr,
            split_out,
            i_lo,
            i_mid - 1,
            j_lo,
            best_j,
        );
    }
    if i_mid < i_hi {
        fill_jenks_row(
            prefix,
            min_j,
            dp_prev,
            dp_curr,
            split_out,
            i_mid + 1,
            i_hi,
            best_j,
            j_hi,
        );
    }
}

fn format_range_label(min: f64, max: f64) -> String {
    format!(
        "{} – {}",
        format_compact_number(min),
        format_compact_number(max)
    )
}

fn format_compact_number(value: f64) -> String {
    if (value - value.round()).abs() < 1e-6 && value.abs() < 1e12 {
        #[allow(clippy::cast_possible_truncation)]
        let rounded = value.round() as i64;
        return rounded.to_string();
    }
    let mut s = String::new();
    let _ = write!(s, "{value:.2}");
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

/// Mapa auxiliar para contagem rápida de classes por atributo numérico.
#[must_use]
pub fn count_numeric_values(layer: &VectorLayer, field: &str) -> BTreeMap<usize, usize> {
    let mut counts = BTreeMap::new();
    let Symbology::Graduated { classes, .. } = &layer.symbology else {
        return counts;
    };
    for feat in &layer.features {
        if let Some(val) = feature_numeric_value(feat, field)
            && let Some((idx, _)) = classes.iter().enumerate().find(|(i, cls)| {
                let shares_upper = classes
                    .get(i + 1)
                    .is_some_and(|next| next.min <= cls.max && cls.min < cls.max);
                if shares_upper {
                    val >= cls.min && val < cls.max
                } else {
                    val >= cls.min && val <= cls.max
                }
            })
        {
            *counts.entry(idx).or_insert(0) += 1;
        }
    }
    counts
}
