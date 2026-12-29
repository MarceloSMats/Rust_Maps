//! Textos da interface (PT-BR).
//!
//! Todos os textos visíveis ficam centralizados aqui para manter a
//! consistência de linguagem e facilitar revisões.

pub const APP_NAME: &str = "RustMaps";
pub const APP_TAGLINE: &str = "Visualizador geoespacial offline, leve e rápido";

// Menus
pub const MENU_FILE: &str = "Arquivo";
pub const MENU_EDIT: &str = "Editar";
pub const MENU_VIEW: &str = "Visualizar";
pub const MENU_TOOLS: &str = "Ferramentas";
pub const MENU_HELP: &str = "Ajuda";

pub const ACT_OPEN: &str = "Abrir…";
pub const ACT_OPEN_WITH_OPTIONS: &str = "Importar com opções…";
pub const ACT_EXPORT_LAYER: &str = "Exportar camada/pasta… (Ctrl+E)";
pub const ACT_SAVE_IMAGE: &str = "Salvar imagem / PDF… (Ctrl+Shift+S)";
pub const ACT_EXIT: &str = "Sair";
pub const ACT_UNDO: &str = "Desfazer";
pub const ACT_REDO: &str = "Refazer";
pub const ACT_SIDEBAR: &str = "Barra lateral";
pub const ACT_STATUSBAR: &str = "Barra de status";
pub const ACT_GRATICULE: &str = "Grade geográfica";
pub const ACT_MANUAL_OFFLINE: &str = "Modo offline manual";
pub const ACT_DARK_THEME: &str = "Tema escuro";
pub const ACT_LIGHT_THEME: &str = "Tema claro";
pub const ACT_TOGGLE_THEME: &str = "Alternar tema";
pub const ACT_RESET_VIEW: &str = "Visão inicial";
pub const ACT_SETTINGS: &str = "Configurações…";
pub const ACT_ABOUT: &str = "Sobre o RustMaps";

// Barra de ferramentas
pub const TOOL_NAVIGATE: &str = "Navegar";
pub const TOOL_PLACEMARK: &str = "Adicionar marcador";
pub const TOOL_POLYGON: &str = "Adicionar polígono";
pub const TOOL_PATH: &str = "Adicionar caminho";
pub const TOOL_CIRCLE: &str = "Adicionar círculo";
pub const TOOL_RULER: &str = "Régua";
pub const TOOL_IMPORT: &str = "Importar arquivo geoespacial (Ctrl+O)";
pub const TOOL_EXPORT_LAYER: &str = "Exportar camada ou pasta (Ctrl+E)";
pub const TOOL_SAVE_IMAGE: &str = "Salvar imagem / PDF (Ctrl+Shift+S)";
pub const TOOL_BASEMAP: &str = "Mapa base";
pub const TOOL_ZOOM_IN: &str = "Aproximar";
pub const TOOL_ZOOM_OUT: &str = "Afastar";
pub const TOOL_NORTH: &str = "Restaurar norte";

// Barra lateral
pub const SIDEBAR_SEARCH: &str = "Pesquisar";
pub const SIDEBAR_PLACES: &str = "Lugares";
pub const SIDEBAR_LAYERS: &str = "Camadas";
pub const SEARCH_HINT: &str = "Buscar por lugar, endereço ou coordenada (DD, GMS, UTM)…";
pub const SEARCH_BUTTON: &str = "Pesquisar";
pub const SEARCH_EMPTY: &str =
    "Digite um nome, endereço ou coordenada (DD, GMS ou UTM) para pesquisar.";
pub const SEARCH_COORD_FOUND: &str = "Coordenada reconhecida";
pub const SEARCH_COORD_FORMAT_LABEL: &str = "Formato";
pub const SEARCH_COORD_DD: &str = "DD (Graus Decimais)";
pub const SEARCH_COORD_DMS: &str = "GMS (Graus, Minutos, Segundos)";
pub const SEARCH_COORD_UTM: &str = "UTM (WGS 84)";
pub const SEARCH_GO_TO: &str = "Ir para";
pub const SEARCH_SAVE_PLACEMARK: &str = "Salvar marcador";
pub const SEARCH_LOCAL_SECTION: &str = "Meus Lugares";
pub const SEARCH_LOCAL_EMPTY: &str = "Nenhuma feição encontrada em Meus Lugares.";
pub const SEARCH_ONLINE_SECTION: &str = "Busca online";
pub const SEARCH_ONLINE_HINT: &str =
    "Pressione Enter ou clique em Pesquisar para consultar online.";
pub const SEARCH_ONLINE_PROVIDER: &str = "Provedor";
pub const SEARCH_ONLINE_LOADING: &str = "Consultando serviço de geocodificação…";
pub const SEARCH_ONLINE_CACHED: &str = "Em cache";
pub const SEARCH_OFFLINE_CACHED_NOTICE: &str = "Offline — mostrando apenas resultados em cache";
pub const SEARCH_ONLINE_EMPTY: &str = "Nenhum resultado encontrado na busca online.";
pub const SEARCH_PROVIDER_NOMINATIM: &str = "Nominatim (OSM)";
pub const SEARCH_PROVIDER_PHOTON: &str = "Photon (Komoot)";
pub const MY_PLACES: &str = "Meus Lugares";
pub const MY_PLACES_EMPTY: &str =
    "Use + Pasta, + Camada, Importar ou arraste arquivos (.shp, .kml, .kmz, .gpkg, .csv) para cá.";
pub const PLACES_ADD_FOLDER: &str = "+ Pasta";
pub const PLACES_ADD_LAYER: &str = "+ Camada";
pub const PLACES_ADD_SAMPLE: &str = "+ Exemplo";
pub const PLACES_IMPORT: &str = "Importar";
pub const PLACES_DEFAULT_FOLDER: &str = "Nova pasta";
pub const PLACES_DEFAULT_LAYER: &str = "Nova camada";
pub const PLACES_SAMPLE_LAYER: &str = "Exemplo Brasília";
pub const PLACES_RENAME: &str = "Renomear";
pub const PLACES_EXPORT: &str = "Exportar…";
pub const PLACES_DELETE: &str = "Excluir";
pub const PLACES_ZOOM_TO: &str = "Enquadrar";
pub const PLACES_MOVE_UP: &str = "Mover para cima";
pub const PLACES_MOVE_DOWN: &str = "Mover para baixo";
pub const PLACES_DROP_CREATE_FOLDER: &str = "Soltar para criar pasta";
pub const PLACES_DROP_MOVE_TO_ROOT: &str = "Soltar para mover para a raiz";
pub const PLACES_STYLE: &str = "Estilo da camada";
pub const PLACES_CONFIRM_DELETE_TITLE: &str = "Confirmar exclusão";
pub const PLACES_CONFIRM_DELETE_FOLDER: &str =
    "Tem certeza que deseja excluir esta pasta e todo o seu conteúdo?";
pub const PLACES_CONFIRM_DELETE_LAYER: &str = "Tem certeza que deseja excluir esta camada?";
pub const PLACES_CONFIRM_DELETE_BTN: &str = "Excluir";
pub const PLACES_CONFIRM_CANCEL_BTN: &str = "Cancelar";
pub const PLACES_STROKE: &str = "Traço";
pub const PLACES_FILL: &str = "Preenchimento";
pub const PLACES_POINT: &str = "Ponto";
pub const PLACES_SELECTED_FEATURE: &str = "Feição selecionada";
pub const PLACES_CLEAR_SELECTION: &str = "Limpar";
pub const PLACES_LAYER_LABEL: &str = "Camada";
pub const LAYERS_BASEMAPS: &str = "Mapas base";
pub const LAYERS_OVERLAYS: &str = "Sobreposições online";
pub const LAYERS_NONE: &str = "Nenhum (grade)";
pub const LAYERS_OVERLAYS_EMPTY: &str = "Nenhuma camada online adicionada.";
pub const LAYERS_ADD_CUSTOM: &str = "+ Adicionar fonte personalizada…";
pub const LAYERS_REMOVE_CUSTOM: &str = "Remover fonte personalizada";
pub const LAYERS_OPACITY: &str = "Opacidade";
pub const LAYERS_LOCAL_RASTERS: &str = "Rasters / DEM locais (GeoTIFF)";
pub const LAYERS_ADD_RASTER: &str = "+ Adicionar GeoTIFF / DEM…";
pub const LAYERS_LOCAL_RASTERS_EMPTY: &str = "Nenhum GeoTIFF ou DEM local carregado.";
pub const RASTER_IS_DEM: &str = "Tratar como DEM (relevo)";
pub const RASTER_STYLE_LABEL: &str = "Estilo";
pub const RASTER_STYLE_RGB: &str = "RGB natural";
pub const RASTER_STYLE_HYPSOMETRIC: &str = "Hipsométrico";
pub const RASTER_STYLE_TERRAIN: &str = "Terreno";
pub const RASTER_STYLE_GRAYSCALE: &str = "Escala de cinza";
pub const RASTER_ZOOM_TO: &str = "Enquadrar raster";
pub const RASTER_REMOVE: &str = "Remover raster";
pub const RASTER_FILE_FILTER_LABEL: &str = "GeoTIFF / COG (.tif, .tiff, .cog)";

// Diálogo de basemap personalizado
pub const CUSTOM_BM_TITLE: &str = "Adicionar mapa base personalizado";
pub const CUSTOM_BM_NAME: &str = "Nome";
pub const CUSTOM_BM_CATEGORY: &str = "Categoria";
pub const CUSTOM_BM_CAT_BASEMAP: &str = "Mapa base";
pub const CUSTOM_BM_CAT_OVERLAY: &str = "Sobreposição";
pub const CUSTOM_BM_URL: &str = "URL de tiles";
pub const CUSTOM_BM_URL_HINT: &str = "https://servidor/{z}/{x}/{y}.png";
pub const CUSTOM_BM_SCHEME: &str = "Esquema";
pub const CUSTOM_BM_SUBDOMAINS: &str = "Subdomínios (opcional)";
pub const CUSTOM_BM_SUBDOMAINS_HINT: &str = "a, b, c";
pub const CUSTOM_BM_ZOOM_RANGE: &str = "Zoom mín. / máx.";
pub const CUSTOM_BM_ATTRIBUTION: &str = "Atribuição obrigatória";
pub const CUSTOM_BM_ATTRIBUTION_HINT: &str = "© Fonte dos dados";
pub const CUSTOM_BM_TERMS_TITLE: &str = "Aviso sobre termos de uso";
pub const CUSTOM_BM_TERMS_BODY: &str = "Serviços proprietários (como Google Maps/Earth e Bing Maps) proíbem acesso direto a tiles fora das APIs oficiais e restringem o cache offline. Use apenas URLs ou chaves com permissão adequada.";
pub const CUSTOM_BM_ACCEPT_TERMS: &str =
    "Compreendo e assumo responsabilidade pelos termos de uso desta fonte";
pub const CUSTOM_BM_NEED_TERMS: &str = "Marque a confirmação dos termos de uso para salvar.";
pub const CUSTOM_BM_SAVE: &str = "Adicionar";
pub const CANCEL: &str = "Cancelar";

// Barra de status
pub const STATUS_ZOOM: &str = "Zoom";
pub const STATUS_SCALE: &str = "Escala";
pub const STATUS_ONLINE: &str = "Online";
pub const STATUS_OFFLINE_MANUAL: &str = "Offline (manual)";
pub const STATUS_OFFLINE_AUTO: &str = "Offline (sem rede)";
pub const STATUS_RETRY_ONLINE: &str = "Tentar reconectar";
pub const STATUS_CACHE: &str = "Cache";
pub const STATUS_READY: &str = "Pronto";
pub const STATUS_COORD_CLICK_HINT: &str =
    "Formato de coordenadas — clique para alternar (GD / GMS / UTM)";
pub const STATUS_BEARING: &str = "Norte";
pub const STATUS_ALT_PREFIX: &str = "Alt";
pub const STATUS_ALT_LOADING: &str = "…";
pub const STATUS_ALT_UNAVAILABLE: &str = "—";
pub const STATUS_ALT_TOOLTIP_TITLE: &str = "Altitude do terreno sob o cursor";
pub const STATUS_ALT_TOOLTIP_LOCAL_DEM: &str = "Fonte: DEM local";
pub const STATUS_ALT_TOOLTIP_TERRARIUM_CACHE: &str = "Fonte: AWS Terrarium DEM (cache offline)";
pub const STATUS_ALT_TOOLTIP_TERRARIUM_ONLINE: &str = "Fonte: AWS Terrarium DEM (online)";
pub const STATUS_ALT_TOOLTIP_LOADING: &str = "Carregando elevação do terreno…";
pub const STATUS_ALT_TOOLTIP_UNAVAILABLE: &str = "Altitude indisponível para esta coordenada.";
pub const STATUS_ALT_TOOLTIP_OFFLINE: &str =
    "Modo offline ativo e tile altimétrico ausente no cache local.";

// Configurações
pub const SETTINGS_TITLE: &str = "Configurações";
pub const SETTINGS_APPEARANCE: &str = "Aparência";
pub const SETTINGS_THEME: &str = "Tema";
pub const SETTINGS_ACCENT: &str = "Cor de destaque";
pub const SETTINGS_COORDS: &str = "Coordenadas";
pub const SETTINGS_COORD_FORMAT: &str = "Formato";
pub const SETTINGS_UNITS: &str = "Unidades";
pub const SETTINGS_ALQUEIRE: &str = "Alqueire";
pub const SETTINGS_CACHE: &str = "Cache offline";
pub const SETTINGS_CACHE_LIMIT: &str = "Limite (GB)";
pub const SETTINGS_CACHE_USAGE: &str = "Uso atual";
pub const SETTINGS_CACHE_CLEAR: &str = "Limpar cache";
pub const SETTINGS_CACHE_NO_EXPIRY: &str =
    "Tiles visitados permanecem válidos offline (despejo LRU).";
pub const SETTINGS_NETWORK: &str = "Rede e Proxy Corporativo";
pub const SETTINGS_NET_DETECTED: &str = "Sistema detectado";
pub const SETTINGS_NET_REFRESH_DETECT: &str = "Atualizar";
pub const SETTINGS_NET_BACKEND: &str = "Motor HTTP";
pub const SETTINGS_NET_BACKEND_AUTO: &str = "Automático (Recomendado)";
pub const SETTINGS_NET_BACKEND_WINHTTP: &str = "Nativo do Windows (WinHTTP — PAC/SSO)";
pub const SETTINGS_NET_BACKEND_REQWEST: &str = "Padrão (Rustls)";
pub const SETTINGS_NET_PROXY_MODE: &str = "Proxy";
pub const SETTINGS_NET_PROXY_SYSTEM: &str = "Automático do sistema";
pub const SETTINGS_NET_PROXY_MANUAL: &str = "Manual";
pub const SETTINGS_NET_PROXY_DIRECT: &str = "Direto (sem proxy)";
pub const SETTINGS_NET_PROXY_URL: &str = "Endereço do proxy";
pub const SETTINGS_NET_PROXY_URL_HINT: &str = "http://proxy.empresa.com:8080";
pub const SETTINGS_NET_PROXY_USER: &str = "Usuário (opcional)";
pub const SETTINGS_NET_PROXY_PASS: &str = "Senha (opcional)";
pub const SETTINGS_NET_NO_PROXY: &str = "Ignorar proxy (No Proxy)";
pub const SETTINGS_NET_NO_PROXY_HINT: &str = "localhost,127.0.0.1,.corp.local";
pub const SETTINGS_NET_CA_CERT: &str = "Certificado CA (.pem/.crt)";
pub const SETTINGS_NET_CA_SELECT: &str = "Selecionar…";
pub const SETTINGS_NET_CA_CLEAR: &str = "Limpar";
pub const SETTINGS_NET_CA_NONE: &str = "Usando certificados confiáveis do sistema";
pub const SETTINGS_NET_ADVANCED: &str = "Opções avançadas (TLS / HTTP)";
pub const SETTINGS_NET_TIMEOUT: &str = "Tempo limite (s)";
pub const SETTINGS_NET_USER_AGENT: &str = "User-Agent";
pub const SETTINGS_NET_UA_RUSTMAPS: &str = "RustMaps padrão";
pub const SETTINGS_NET_UA_BROWSER: &str = "Compatível com navegador (Chrome)";
pub const SETTINGS_NET_FORCE_HTTP1: &str = "Forçar HTTP/1.1 (proxies legados)";
pub const SETTINGS_NET_IGNORE_TLS: &str = "Ignorar erros de certificado TLS (inseguro)";
pub const SETTINGS_NET_IGNORE_TLS_WARN: &str = "Atenção: desativar a verificação TLS reduz a segurança; use apenas se a CA corporativa não puder ser instalada.";
pub const SETTINGS_NET_APPLY: &str = "Aplicar e reconectar";
pub const SETTINGS_NET_TEST: &str = "Testar conexão";
pub const SETTINGS_NET_TESTING: &str = "Testando Esri, Wayback, Sentinel-2 e OSM…";
pub const SETTINGS_NET_UNSAVED_HINT: &str =
    "Alterações pendentes — clique em \"Aplicar e reconectar\".";
pub const SETTINGS_NET_LAST_ERR: &str = "Último erro de rede";
pub const SETTINGS_NET_ACTIVE_BACKEND: &str = "Motor ativo";
pub const SETTINGS_NET_OPEN_HINT: &str = "Configurar rede / proxy";
pub const ALQUEIRE_PAULISTA: &str = "Paulista (2,42 ha)";
pub const ALQUEIRE_MINEIRO: &str = "Mineiro/goiano (4,84 ha)";
pub const CLOSE: &str = "Fechar";

// Sobre
pub const ABOUT_LICENSE: &str = "Licença: MIT OU Apache-2.0";
pub const ABOUT_VERSION: &str = "Versão";
pub const ABOUT_BODY: &str =
    "Visualizador geoespacial em Rust focado em desempenho, leveza e uso offline.";
pub const ABOUT_TAB_GENERAL: &str = "Sobre";
pub const ABOUT_TAB_ATTRIBUTIONS: &str = "Atribuições de Dados";
pub const ABOUT_TAB_LICENSES: &str = "Licenças de Terceiros";
pub const ABOUT_REPOSITORY: &str = "Repositório";
pub const ABOUT_DIAGNOSTICS_TITLE: &str = "Orçamento de Memória e Desempenho";
pub const ABOUT_MEM_WORKSPACE: &str = "Vetores em memória";
pub const ABOUT_MEM_RTREE: &str = "Índice espacial (R-tree)";
pub const ABOUT_MEM_GPU_TILES: &str = "Cache GPU de tiles";
pub const ABOUT_MEM_GPU_VECTORS: &str = "Geometrias na GPU";
pub const ABOUT_MEM_DISK_CACHE: &str = "Cache offline em disco";
pub const ABOUT_TARGETS_NOTE: &str =
    "Metas 1.0: executável < 30 MB • RAM ociosa < 150 MB • inicialização < 1 s";
pub const ABOUT_ATTRIBUTIONS_INTRO: &str =
    "Fontes de mapas, altimetria e geocodificação utilizadas pelo RustMaps:";
pub const ABOUT_ATTR_TERRARIUM: &str = "AWS Terrain Tiles / Terrarium — Dados de elevação SRTM/GMTED/NED/ETOPO (Mapzen / Registry of Open Data on AWS)";
pub const ABOUT_ATTR_NOMINATIM: &str =
    "Nominatim — Geocodificação © Contribuidores do OpenStreetMap (ODbL)";
pub const ABOUT_ATTR_PHOTON: &str =
    "Photon — Geocodificação por Komoot © Contribuidores do OpenStreetMap";
pub const ABOUT_ATTR_WAYBACK: &str =
    "Esri World Imagery Wayback — Imagens históricas © Esri e fornecedores";
pub const ABOUT_LICENSES_SEARCH_HINT: &str = "Filtrar componente ou licença…";
pub const ABOUT_LICENSES_COUNT: &str = "componentes de terceiros";
pub const ABOUT_LICENSES_COPY_ALL: &str = "Copiar todas";
pub const ABOUT_LICENSES_COPIED: &str = "Licenças copiadas para a área de transferência.";

// Importação e Drag-and-Drop (F3)
pub const DROP_OVERLAY_TITLE: &str = "Solte arquivos geoespaciais aqui";
pub const DROP_OVERLAY_SUBTITLE: &str =
    "SHP, KML, KMZ, GeoPackage (.gpkg), CSV/WKT ou GeoTIFF (.tif/.tiff/.cog)";
pub const STATUS_IMPORTING: &str = "Importando polígonos…";
pub const IMPORT_DIALOG_TITLE_SHP: &str = "Importar Shapefile";
pub const IMPORT_DIALOG_TITLE_GPKG: &str = "Importar GeoPackage";
pub const IMPORT_DIALOG_TITLE_CSV: &str = "Assistente de Importação CSV";
pub const IMPORT_CONFIRM: &str = "Importar para Meus Lugares";
pub const IMPORT_CRS_LABEL: &str = "Sistema de Referência (SRC)";
pub const IMPORT_CRS_DETECTED: &str = "Detectado";
pub const IMPORT_CRS_UNKNOWN: &str =
    "SRC não detectado (.prj ausente ou desconhecido). Escolha abaixo:";
pub const IMPORT_CRS_CUSTOM_EPSG: &str = "EPSG personalizado (opcional):";
pub const IMPORT_CRS_INVALID_EPSG: &str = "Código EPSG inválido ou não reconhecido.";
pub const IMPORT_ENCODING_LABEL: &str = "Codificação de texto";
pub const IMPORT_ENCODING_CPG_HINT: &str = "Detectado via arquivo .cpg";
pub const IMPORT_ENCODING_GUESS_HINT: &str = "Sem .cpg — confira os acentos na prévia abaixo:";
pub const IMPORT_PREVIEW_LABEL: &str = "Pré-visualização";
pub const IMPORT_GPKG_SELECT_ALL: &str = "Selecionar todas";
pub const IMPORT_GPKG_CLEAR: &str = "Limpar";
pub const IMPORT_GPKG_NO_TABLES: &str =
    "Nenhuma camada vetorial (features) encontrada neste GeoPackage.";
pub const IMPORT_GPKG_NEED_ONE: &str = "Selecione ao menos uma camada para importar.";
pub const IMPORT_CSV_DELIMITER: &str = "Delimitador";
pub const IMPORT_CSV_HAS_HEADERS: &str = "Primeira linha contém cabeçalhos";
pub const IMPORT_CSV_GEOM_MODE: &str = "Geometria";
pub const IMPORT_CSV_MODE_LATLON: &str = "Coordenadas X/Y (Lon/Lat)";
pub const IMPORT_CSV_MODE_WKT: &str = "Coluna WKT";
pub const IMPORT_CSV_COL_LON: &str = "Coluna X / Longitude";
pub const IMPORT_CSV_COL_LAT: &str = "Coluna Y / Latitude";
pub const IMPORT_CSV_COL_WKT: &str = "Coluna WKT";
pub const IMPORT_CSV_DECIMAL_COMMA: &str = "Vírgula decimal (ex.: -23,55)";
pub const IMPORT_FILE_FILTER_LABEL: &str = "Arquivos geoespaciais";
pub const IMPORT_UNSUPPORTED_ERR: &str =
    "Formato não suportado. Use .shp, .kml, .kmz, .gpkg, .csv ou .tif/.tiff/.cog.";

// Ferramentas de desenho, edição e régua (F4)
pub const TOOL_EDIT_VERTICES: &str = "Editar vértices";
pub const TOOL_WAYBACK: &str = "Imagens históricas";
pub const TOOL_TABLE: &str = "Tabela";
pub const MENU_TOOLS_EDIT_VERTICES: &str = "Editar vértices (E)";
pub const MENU_TOOLS_CIRCLE: &str = "Adicionar círculo geodésico (C)";
pub const MENU_TOOLS_WAYBACK: &str = "Imagens históricas Wayback (H)";
pub const MENU_TOOLS_TABLE: &str = "Tabela de atributos (T)";

pub const DRAW_PLACEMARK_DEFAULT: &str = "Marcador";
pub const DRAW_PATH_DEFAULT: &str = "Caminho";
pub const DRAW_POLYGON_DEFAULT: &str = "Polígono";
pub const DRAW_CIRCLE_DEFAULT: &str = "Círculo";

pub const DRAFT_FINISH: &str = "Concluir";
pub const DRAFT_CANCEL: &str = "Cancelar";
pub const DRAFT_UNDO_VERTEX: &str = "Desfazer vértice";
pub const DRAFT_HINT_POINT: &str = "Clique no mapa para adicionar um marcador.";
pub const DRAFT_HINT_PATH: &str =
    "Clique para adicionar pontos • Duplo clique ou Enter para concluir • Esc para cancelar";
pub const DRAFT_HINT_POLYGON: &str =
    "Clique para adicionar vértices (mín. 3) • Duplo clique ou Enter para fechar";
pub const DRAFT_HINT_CIRCLE_CENTER: &str = "Clique no mapa para definir o centro do círculo.";
pub const DRAFT_HINT_CIRCLE_RADIUS: &str =
    "Mova e clique para definir o raio geodésico do círculo • Esc para cancelar";
pub const DRAFT_HINT_EDIT_VERTICES: &str = "Arraste vértices • Clique nos pontos médios (+) para inserir • Botão direito remove vértice • Shift+arrasto move feição";
pub const DRAFT_NO_FEATURE_EDIT: &str =
    "Clique sobre uma feição no mapa (ou selecione-a em Lugares) para editar vértices.";

pub const RULER_TITLE: &str = "Régua Geodésica";
pub const RULER_MODE_LINE: &str = "Linha";
pub const RULER_MODE_POLYGON: &str = "Polígono";
pub const RULER_MODE_CIRCLE: &str = "Círculo";
pub const RULER_TOTAL_DIST: &str = "Comprimento total";
pub const RULER_LAST_SEG: &str = "Último trecho";
pub const RULER_AZIMUTH: &str = "Azimute";
pub const RULER_RADIUS: &str = "Raio geodésico";
pub const RULER_PERIMETER: &str = "Perímetro";
pub const RULER_AREA: &str = "Área";
pub const RULER_CLEAR: &str = "Limpar";
pub const RULER_SAVE: &str = "Salvar em Meus Lugares";
pub const RULER_HINT: &str =
    "Clique no mapa para medir com cálculo elipsoidal WGS84. Segure Alt para ignorar aderência.";

// Propriedades da feição e Tabela de Atributos (F4)
pub const FEAT_PROP_NAME: &str = "Nome";
pub const FEAT_PROP_DESC: &str = "Descrição";
pub const FEAT_PROP_METRICS: &str = "Métricas geodésicas";
pub const FEAT_PROP_LENGTH: &str = "Comprimento";
pub const FEAT_PROP_PERIMETER: &str = "Perímetro";
pub const FEAT_PROP_AREA: &str = "Área";
pub const FEAT_PROP_APPLY: &str = "Aplicar";
pub const FEAT_PROP_CUSTOM_STYLE: &str = "Estilo próprio da feição";
pub const FEAT_PROP_STROKE_WIDTH: &str = "Espessura";
pub const FEAT_PROP_POINT_SIZE: &str = "Tamanho";
pub const FEAT_PROP_EDIT_VERTICES: &str = "Editar vértices";
pub const FEAT_PROP_DELETE: &str = "Excluir feição";
pub const PLACES_OPEN_TABLE: &str = "Tabela de atributos";

// Estilo por seleção múltipla (Seção 7)
pub const FEAT_STYLE_SELECTED_COUNT: &str = "feições selecionadas";
pub const FEAT_STYLE_SELECTED_STYLE: &str = "Aplicar estilo a todas as selecionadas";
pub const FEAT_STYLE_LAYER_STYLE: &str = "Aplicar estilo a toda a camada";
pub const FEAT_STYLE_LABEL: &str = "Rótulo da feição";
pub const FEAT_STYLE_LABEL_ENABLE: &str = "Exibir rótulo próprio";
pub const FEAT_STYLE_LABEL_FIELD: &str = "Campo do rótulo";
pub const FEAT_STYLE_LABEL_SIZE: &str = "Tamanho";

// Quadro de estilo flutuante (Seção 8)
pub const STYLE_PANEL_TITLE: &str = "Estilo da camada";
pub const STYLE_PANEL_HEADER_SELECTED: &str = "Editando: {} feições selecionadas";
pub const STYLE_PANEL_HEADER_LAYER: &str = "Editando: toda a camada";
pub const STYLE_PANEL_CLOSE: &str = "Fechar";
pub const STYLE_PANEL_OPEN_CONTEXT: &str = "Estilo…";
pub const STYLE_PANEL_OPEN_HEADER: &str = "Estilo da camada";

pub const TABLE_TITLE: &str = "Tabela de Atributos";
pub const TABLE_FILTER_HINT: &str = "Filtrar por nome, descrição ou atributo…";
pub const TABLE_COL_NAME: &str = "Nome";
pub const TABLE_COL_GEOM: &str = "Geometria";
pub const TABLE_ADD_FIELD: &str = "+ Campo";
pub const TABLE_ADD_FIELD_HINT: &str = "Nome do novo campo";
pub const TABLE_DEFAULT_VAL_HINT: &str = "Valor padrão";
pub const TABLE_ADD_BTN: &str = "Criar";
pub const TABLE_REMOVE_FIELD: &str = "Remover campo";
pub const TABLE_GOTO: &str = "Ir para";
pub const TABLE_DELETE_ROW: &str = "Excluir feição";
pub const TABLE_EMPTY_LAYER: &str = "Nenhuma feição encontrada com o filtro atual.";
pub const TABLE_ROWS_COUNT: &str = "feições";

// Data da imagem e Wayback (F4)
pub const STATUS_IMAGERY_PREFIX: &str = "Imagem:";
pub const STATUS_IMAGERY_EMPTY: &str = "Imagem: sem data";
pub const STATUS_IMAGERY_INSPECT: &str = "Inspecionar data da imagem sob o centro/cursor";
pub const WAYBACK_TITLE: &str = "Imagens Históricas";
pub const HISTORY_PROVIDER_WAYBACK: &str = "Esri Wayback";
pub const HISTORY_PROVIDER_EOX: &str = "EOX Sentinel-2";
pub const WAYBACK_USE_EOX_BTN: &str = "Usar EOX Sentinel-2";
pub const EOX_HISTORY_ACTIVE_BADGE: &str = "EOX Sentinel-2";
pub const EOX_HISTORY_RESOLUTION_HINT: &str = "10 m • anual";
pub const WAYBACK_CURRENT_IMG: &str = "Imagem atual";
pub const WAYBACK_LOCAL_CHANGES: &str = "Somente alterações locais";
pub const WAYBACK_LOADING: &str = "Carregando catálogo histórico…";
pub const WAYBACK_NO_RELEASES: &str = "Catálogo Wayback indisponível offline.";
pub const WAYBACK_ACTIVE_BADGE: &str = "Wayback";
pub const WAYBACK_CLOSE: &str = "Fechar linha do tempo";
pub const LAYERS_WAYBACK_BTN: &str = "Abrir linha do tempo Wayback";
pub const WAYBACK_RETRY: &str = "Tentar novamente";
pub const WAYBACK_OPEN_NET_SETTINGS: &str = "Configurar rede";
pub const WAYBACK_BLOCKED_HINT: &str =
    "Acesso bloqueado pelo proxy/firewall (HTTP 403) para imagens históricas.";
pub const WAYBACK_LOCAL_LOADING: &str = "Filtrando datas com alterações neste local…";
pub const WAYBACK_NO_LOCAL_CHANGES: &str =
    "Nenhuma data histórica distinta encontrada neste zoom/local.";

// Simbologia temática e rótulos (F5)
pub const SYMBOLOGY_SECTION: &str = "Simbologia";
pub const SYMBOLOGY_MODE_SINGLE: &str = "Simples";
pub const SYMBOLOGY_MODE_CATEGORIZED: &str = "Categorizada";
pub const SYMBOLOGY_MODE_GRADUATED: &str = "Graduada";
pub const SYMBOLOGY_FIELD: &str = "Campo";
pub const SYMBOLOGY_METHOD: &str = "Método";
pub const SYMBOLOGY_RAMP: &str = "Rampa de cores";
pub const SYMBOLOGY_CLASSES: &str = "Classes";
pub const SYMBOLOGY_CLASSIFY: &str = "Classificar";
pub const SYMBOLOGY_LEGEND: &str = "Legenda";
pub const SYMBOLOGY_FIELD_FEATURE_NAME: &str = "Nome da feição";
pub const SYMBOLOGY_NO_FIELDS: &str = "Nenhum campo de atributo encontrado na camada.";
pub const SYMBOLOGY_NO_CATEGORIES: &str =
    "Clique em Classificar para gerar as categorias do campo.";
pub const SYMBOLOGY_NO_GRADUATED: &str =
    "Clique em Classificar com um campo numérico para gerar as classes.";
pub const SYMBOLOGY_TOGGLE_VISIBLE_HINT: &str = "Mostrar ou ocultar esta legenda no mapa";

pub const LABELS_SECTION: &str = "Rótulos";
pub const LABELS_ENABLE: &str = "Exibir rótulos";
pub const LABELS_FIELD: &str = "Campo do rótulo";
pub const LABELS_SIZE: &str = "Tamanho";
pub const LABELS_TEXT_COLOR: &str = "Cor do texto";
pub const LABELS_HALO_COLOR: &str = "Cor do contorno";
pub const LABELS_MIN_ZOOM: &str = "Zoom mínimo";

// Balões informativos (F5)
pub const BALLOON_VIEW: &str = "Ver balão";
pub const BALLOON_NO_DESC: &str = "Sem descrição";
pub const BALLOON_ATTRS: &str = "Atributos";

// Popup de coordenadas em clique direito (ferramenta Navegar)
pub const COORD_POPUP_TITLE: &str = "Coordenadas";
pub const COORD_POPUP_COPY: &str = "Copiar coordenadas";
pub const COORD_POPUP_CREATE_PLACEMARK: &str = "Criar marcador aqui";
pub const COORD_POPUP_NAME_LABEL: &str = "Nome do marcador";
pub const COORD_POPUP_NAME_HINT: &str = "Ex.: Meu ponto de referência";
pub const COORD_POPUP_CREATE: &str = "Criar";
pub const COORD_COPIED: &str = "Coordenadas copiadas para a área de transferência.";

// Popup de feição em clique direito (ferramenta Navegar)
pub const FEAT_POPUP_TITLE: &str = "Feição";
pub const FEAT_POPUP_AREA: &str = "Área";
pub const FEAT_POPUP_PERIMETER: &str = "Perímetro";
pub const FEAT_POPUP_LENGTH: &str = "Comprimento";
pub const FEAT_POPUP_SELECT: &str = "Selecionar feição";
pub const FEAT_POPUP_TABLE: &str = "Abrir tabela de atributos";
pub const FEAT_POPUP_COPY: &str = "Copiar coordenadas";

// Análise Geoespacial e Conversor de Coordenadas (F6)
pub const MENU_TOOLS_ANALYSIS: &str = "Análise Geoespacial (A)";
pub const MENU_TOOLS_CONVERTER: &str = "Conversor de Coordenadas / Ir para (K)";
pub const TOOL_ANALYSIS: &str = "Análise Geoespacial (A)";
pub const TOOL_CONVERTER: &str = "Conversor de Coordenadas / Ir para (K)";

pub const ANALYSIS_TITLE: &str = "Análise Geoespacial";
pub const ANALYSIS_OPERATION: &str = "Operação";
pub const ANALYSIS_OP_BUFFER: &str = "Buffer geodésico";
pub const ANALYSIS_OP_INTERSECTION: &str = "Interseção";
pub const ANALYSIS_OP_UNION: &str = "União";
pub const ANALYSIS_OP_DIFFERENCE: &str = "Diferença";
pub const ANALYSIS_OP_CLIP: &str = "Recorte";
pub const ANALYSIS_OP_DISSOLVE: &str = "Dissolver";
pub const ANALYSIS_OP_CENTROID: &str = "Centroide";
pub const ANALYSIS_OP_CONVEX_HULL: &str = "Envoltória convexa";
pub const ANALYSIS_OP_BBOX: &str = "Caixa envolvente (BBox)";
pub const ANALYSIS_OP_SIMPLIFY: &str = "Simplificar";

pub const ANALYSIS_LAYER_A: &str = "Camada A";
pub const ANALYSIS_LAYER_B: &str = "Camada B";
pub const ANALYSIS_NO_LAYERS: &str = "Nenhuma camada vetorial disponível em Meus Lugares.";
pub const ANALYSIS_DISTANCE_M: &str = "Distância (m)";
pub const ANALYSIS_BUFFER_HINT: &str = "Positiva expande; negativa contrai polígonos.";
pub const ANALYSIS_DISSOLVE_RESULT: &str = "Dissolver resultado";
pub const ANALYSIS_GROUP_FIELD: &str = "Campo de agrupamento";
pub const ANALYSIS_GROUP_ALL: &str = "Todos (unir tudo)";
pub const ANALYSIS_TOLERANCE_M: &str = "Tolerância (m)";
pub const ANALYSIS_SIMPLIFY_METHOD: &str = "Método";
pub const ANALYSIS_METHOD_DP: &str = "Douglas-Peucker";
pub const ANALYSIS_METHOD_VW: &str = "Visvalingam-Whyatt";
pub const ANALYSIS_MODE_SCOPE: &str = "Modo";
pub const ANALYSIS_MODE_PER_FEATURE: &str = "Por feição";
pub const ANALYSIS_MODE_WHOLE_LAYER: &str = "Camada inteira";
pub const ANALYSIS_OUTPUT_LAYER: &str = "Camada de saída";
pub const ANALYSIS_RUN: &str = "Executar";
pub const ANALYSIS_REPAIRED_NOTICE: &str =
    "feição(ões) com geometria inválida reparada(s) automaticamente";
pub const ANALYSIS_ERR_SELECT_A: &str = "Selecione a camada A para executar a operação.";
pub const ANALYSIS_ERR_SELECT_B: &str = "Selecione a camada B para executar a operação.";
pub const ANALYSIS_ERR_INVALID_DIST: &str = "Informe uma distância finita diferente de zero.";
pub const ANALYSIS_ERR_INVALID_TOL: &str = "Informe uma tolerância finita maior que zero.";

pub const CONVERTER_TITLE: &str = "Conversor de Coordenadas / Ir para";
pub const CONVERTER_SOURCE_CRS: &str = "SRC de origem";
pub const CONVERTER_TARGET_CRS: &str = "SRC de destino";
pub const CONVERTER_SWAP_CRS: &str = "Inverter origem e destino";
pub const CONVERTER_USE_MAP_CENTER: &str = "Usar centro do mapa";
pub const CONVERTER_FREE_TEXT: &str = "Texto livre (DD / GMS / UTM)";
pub const CONVERTER_FREE_TEXT_HINT: &str =
    "Ex.: -23,5505 -46,6333 • 23°33'01\"S 46°37'59\"O • 23S 333123 7394567";
pub const CONVERTER_PARSE_TEXT: &str = "Interpretar";
pub const CONVERTER_X_LON: &str = "X / Lon";
pub const CONVERTER_Y_LAT: &str = "Y / Lat";
pub const CONVERTER_CONVERT: &str = "Converter";
pub const CONVERTER_RESULT: &str = "Resultado";
pub const CONVERTER_COPY: &str = "Copiar";
pub const CONVERTER_COPIED: &str = "Copiado para a área de transferência.";
pub const CONVERTER_GOTO: &str = "Ir para coordenada";
pub const CONVERTER_CREATE_PLACEMARK: &str = "Criar marcador";
pub const CONVERTER_SUMMARY: &str = "Resumo de formatos";
pub const CONVERTER_SUMMARY_WGS84_DD: &str = "WGS 84 (DD)";
pub const CONVERTER_SUMMARY_WGS84_DMS: &str = "WGS 84 (GMS)";
pub const CONVERTER_SUMMARY_SIRGAS_UTM: &str = "SIRGAS 2000 / UTM";
pub const CONVERTER_SUMMARY_WGS84_UTM: &str = "WGS 84 / UTM";
pub const CONVERTER_SIRGAS_OUT_OF_RANGE: &str = "Fora das zonas oficiais (18S–25S / 11N–22N)";
pub const CONVERTER_ERR_INVALID_TEXT: &str =
    "Não foi possível interpretar o texto (use DD, GMS ou UTM).";
pub const CONVERTER_ERR_INVALID_XY: &str = "Informe valores numéricos finitos para X/Lon e Y/Lat.";
pub const CONVERTER_ERR_INVALID_EPSG: &str = "Código EPSG inválido ou não reconhecido.";
pub const CONVERTER_PLACEMARK_DESC: &str = "Coordenada convertida no RustMaps";

// Exportação vetorial e cartográfica (F7)
pub const EXPORT_LAYER_TITLE: &str = "Exportar Camada / Pasta";
pub const EXPORT_LAYER_TARGET: &str = "Alvo da exportação";
pub const EXPORT_LAYER_ALL_PLACES: &str = "Meus Lugares (todo o projeto)";
pub const EXPORT_LAYER_FORMAT: &str = "Formato de saída";
pub const EXPORT_LAYER_FMT_KML: &str = "KML (.kml)";
pub const EXPORT_LAYER_FMT_KMZ: &str = "KMZ compactado (.kmz)";
pub const EXPORT_LAYER_FMT_SHP: &str = "Shapefile (.shp)";
pub const EXPORT_LAYER_FMT_GPKG: &str = "GeoPackage (.gpkg)";
pub const EXPORT_LAYER_FMT_CSV: &str = "CSV / WKT (.csv)";
pub const EXPORT_LAYER_CRS: &str = "SRC de saída";
pub const EXPORT_LAYER_KML_CRS_NOTE: &str =
    "KML e KMZ utilizam sempre WGS 84 (EPSG:4326) conforme o padrão OGC.";
pub const EXPORT_LAYER_ENCODING: &str = "Codificação de texto";
pub const EXPORT_LAYER_CSV_MODE: &str = "Geometria CSV";
pub const EXPORT_LAYER_CSV_LATLON: &str = "Lat/Lon (ou X/Y)";
pub const EXPORT_LAYER_CSV_WKT: &str = "Coluna WKT";
pub const EXPORT_LAYER_CSV_DELIMITER: &str = "Delimitador";
pub const EXPORT_LAYER_CSV_DELIM_COMMA: &str = "Vírgula (,)";
pub const EXPORT_LAYER_CSV_DELIM_SEMI: &str = "Ponto e vírgula (;)";
pub const EXPORT_LAYER_CSV_BOM: &str = "Incluir BOM UTF-8 (compatível com Excel)";
pub const EXPORT_LAYER_BTN: &str = "Exportar…";
pub const EXPORT_LAYER_FILES_WRITTEN: &str = "Arquivos gravados";
pub const EXPORT_LAYER_WARNINGS: &str = "Avisos";
pub const EXPORT_LAYER_ERR_EMPTY: &str = "Nenhuma camada ou feição disponível para exportar.";
pub const EXPORT_LAYER_ERR_NO_TARGET: &str = "O alvo selecionado não existe mais em Meus Lugares.";

pub const EXPORT_IMG_TITLE: &str = "Salvar Imagem / PDF do Mapa";
pub const EXPORT_IMG_FORMAT: &str = "Formato";
pub const EXPORT_IMG_FMT_PNG: &str = "PNG";
pub const EXPORT_IMG_FMT_JPG: &str = "JPG";
pub const EXPORT_IMG_FMT_PDF: &str = "PDF";
pub const EXPORT_IMG_QUALITY: &str = "Qualidade JPEG";
pub const EXPORT_IMG_SCALE: &str = "Resolução";
pub const EXPORT_IMG_SCALE_1X: &str = "1×";
pub const EXPORT_IMG_SCALE_2X: &str = "2×";
pub const EXPORT_IMG_SCALE_4X: &str = "4×";
pub const EXPORT_IMG_SCALE_CUSTOM: &str = "Personalizado";
pub const EXPORT_IMG_WIDTH: &str = "Largura (px)";
pub const EXPORT_IMG_HEIGHT: &str = "Altura (px)";
pub const EXPORT_IMG_PREVIEW_DIMS: &str = "Dimensões finais";
pub const EXPORT_IMG_MAP_TITLE: &str = "Título do mapa";
pub const EXPORT_IMG_MAP_SUBTITLE: &str = "Subtítulo";
pub const EXPORT_IMG_DEFAULT_TITLE: &str = "Mapa RustMaps";
pub const EXPORT_IMG_LAYOUT_SECTION: &str = "Elementos cartográficos";
pub const EXPORT_IMG_OPT_LEGEND: &str = "Legenda automática";
pub const EXPORT_IMG_OPT_SCALE_BAR: &str = "Barra de escala";
pub const EXPORT_IMG_OPT_NORTH: &str = "Seta de norte";
pub const EXPORT_IMG_OPT_COORDS: &str = "Coordenadas";
pub const EXPORT_IMG_OPT_ATTRIBUTION: &str = "Atribuição";
pub const EXPORT_IMG_OPT_LIGHT_PRINT: &str = "Fundo claro para impressão";
pub const EXPORT_IMG_SAVE_BTN: &str = "Salvar…";
pub const EXPORT_IMG_ERR_DIMS: &str = "Informe largura e altura entre 320 e 4096 pixels.";
pub const EXPORT_IMG_SUCCESS: &str = "Mapa exportado com sucesso em";

// Rasters locais e Perfil de elevação (F8)
pub const MENU_TOOLS_PROFILE: &str = "Perfil de elevação (V)";
pub const TOOL_PROFILE: &str = "Perfil de elevação (V)";
pub const ELEV_PROFILE_TITLE: &str = "Perfil de elevação";
pub const ELEV_RULER_LINE_TITLE: &str = "Régua Geodésica (Linha)";
pub const ELEV_NO_LINE_NOTICE: &str = "Selecione uma feição de linha em Meus Lugares ou meça uma linha na Régua Geodésica para gerar o perfil de elevação.";
pub const ELEV_LOADING: &str = "Calculando perfil de elevação…";
pub const ELEV_EMPTY: &str = "Nenhuma amostra altimétrica disponível para esta linha.";
pub const ELEV_TOTAL_DIST: &str = "Distância total";
pub const ELEV_MIN: &str = "Alt. mínima";
pub const ELEV_MAX: &str = "Alt. máxima";
pub const ELEV_ASCENT: &str = "Subida acumulada";
pub const ELEV_DESCENT: &str = "Descida acumulada";
pub const ELEV_MAX_SLOPE: &str = "Declividade máx.";
pub const ELEV_AVG_SLOPE: &str = "Declividade média";
pub const ELEV_SOURCE: &str = "Fonte";
pub const ELEV_EXPORT_PNG: &str = "Exportar gráfico (PNG)…";
pub const ELEV_EXPORT_OK: &str = "Gráfico exportado com sucesso em";
pub const ELEV_EXPORT_ERR: &str = "Falha ao exportar gráfico";
pub const ELEV_HOVER_DIST: &str = "Distância";
pub const ELEV_HOVER_ELEV: &str = "Altitude";
pub const ELEV_HOVER_SLOPE: &str = "Declividade";
pub const ELEV_NO_DATA_VAL: &str = "—";

// Serviços OGC e KML NetworkLink (F9)
pub const LAYERS_ADD_OGC_BTN: &str = "Serviço OGC / NetworkLink…";
pub const LAYERS_WFS_HEADER: &str = "Camadas WFS (Vetorial)";
pub const LAYERS_WFS_EMPTY: &str = "Nenhuma camada WFS adicionada.";
pub const LAYERS_NETLINK_HEADER: &str = "KML NetworkLink";
pub const LAYERS_NETLINK_EMPTY: &str = "Nenhum KML NetworkLink adicionado.";
pub const LAYERS_REFRESH_NOW: &str = "Atualizar agora";
pub const LAYERS_REMOVE_SERVICE: &str = "Remover serviço";
pub const OGC_DIALOG_TITLE: &str = "Adicionar Serviço Online (OGC / NetworkLink)";
pub const OGC_TAB_WMS_WMTS: &str = "WMS / WMTS";
pub const OGC_TAB_WFS: &str = "WFS (Vetorial)";
pub const OGC_TAB_NETLINK: &str = "KML NetworkLink";
pub const OGC_SERVICE_TYPE: &str = "Protocolo";
pub const OGC_URL_LABEL: &str = "URL do serviço";
pub const OGC_FETCH_CAPS: &str = "Consultar GetCapabilities";
pub const OGC_FETCHING: &str = "Consultando servidor…";
pub const OGC_LAYER_LABEL: &str = "Camada";
pub const OGC_STYLE_LABEL: &str = "Estilo";
pub const OGC_FORMAT_LABEL: &str = "Formato";
pub const OGC_MATRIX_SET_LABEL: &str = "TileMatrixSet";
pub const OGC_CATEGORY_LABEL: &str = "Tipo no mapa";
pub const OGC_DISPLAY_NAME_LABEL: &str = "Nome de exibição";
pub const OGC_ADD_TO_MAP: &str = "Adicionar ao mapa";
pub const OGC_WFS_TILE_ZOOM: &str = "Zoom dos tiles";
pub const OGC_NETLINK_NAME: &str = "Nome da camada";
pub const OGC_NETLINK_URL: &str = "URL do KML / KMZ";
pub const OGC_NETLINK_INTERVAL: &str = "Atualização periódica (s, 0 = manual)";
pub const OGC_NETLINK_STATUS_LOADING: &str = "Atualizando…";
pub const OGC_NETLINK_STATUS_CACHE: &str = "cache offline";
pub const OGC_NETLINK_STATUS_ONLINE: &str = "online";
pub const OGC_ERR_URL_EMPTY: &str = "Informe uma URL HTTP/HTTPS válida.";
pub const OGC_ERR_NO_LAYER: &str = "Selecione uma camada após consultar GetCapabilities.";
pub const OGC_ERR_NAME_EMPTY: &str = "Informe um nome para a camada.";
pub const OGC_WFS_ZOOM_HINT: &str = "Aproxime o mapa para carregar tiles WFS";
