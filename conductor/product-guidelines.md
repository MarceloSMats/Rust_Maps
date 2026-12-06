# Diretrizes do Produto — RustMaps

## Idioma e Tom de Voz
- **100% Português do Brasil (PT-BR):** toda a interface visível ao usuário (menus, botões, dicas, mensagens de erro, relatórios, exportações e janela Sobre) deve estar em PT-BR claro, técnico e conciso.
- **Centralização de textos:** todas as strings de interface devem ser definidas exclusivamente em `crates/rm_app/src/strings.rs`.
- **Terminologia cartográfica consistente:** usar termos padronizados do domínio GIS brasileiro (`SRC` para Sistema de Referência de Coordenadas, `feição`, `camada`, `marcador`, `alqueire paulista`, `coordenadas DD/GMS/UTM`, `enquadrar`).
- **Mensagens de erro acionáveis:** erros de importação, SRC ausente, geometria inválida ou falha de rede devem explicar claramente a causa e oferecer o caminho de correção ao usuário (ex.: seletor manual de SRC/codificação ou modo offline).

## Identidade Visual e Layout
- **Estética GeoLibre moderna:** paleta *zinc* (inspirada em `shadcn/ui`) com suporte a **tema escuro** (padrão) e **tema claro**, 5 cores de destaque configuráveis (`Azul`, `Violeta`, `Esmeralda`, `Rosa`, `Âmbar`), cantos arredondados sutis, espaçamento consistente e ícones `Phosphor` (`egui-phosphor`).
- **Layout clássico Google Earth Pro:** barra superior de menus e ferramentas, painel lateral esquerdo com abas **Pesquisar / Lugares / Camadas**, área central de mapa em tela cheia e barra de status inferior (coordenadas, escala, zoom, data da imagem, conectividade e uso do cache).
- **Sobreposições não intrusivas:** painéis contextuais (régua geodésica, quadro de estilo flutuante, linha do tempo Wayback, perfil de elevação, popups de clique direito) devem flutuar sobre o mapa sem obstruir a navegação.

## Princípios de Experiência do Usuário (UX)
- **UI sempre responsiva (zero travamento):** importações, rede HTTP, decodificação de tiles, leitura GeoTIFF/DEM e tesselação pesada devem rodar fora da thread principal ou em paralelo (`rayon`), disparando `ctx.request_repaint()` quando prontos.
- **Sem "Lugares Temporários":** todo arquivo importado ou desenho criado vai diretamente para **"Meus Lugares"** com salvamento automático transacional em `meus_lugares.gpkg`.
- **Desfazer/Refazer universal:** toda mutação de dados em "Meus Lugares" (desenho, edição de vértices, importação, estilo, rótulo, exclusão, análise espacial, criação via popup) deve passar pelo padrão `WorkspaceCommand` para suportar `Ctrl+Z` / `Ctrl+Y`.
- **Unidade agrária padrão:** exibir áreas rurais em **Alqueire Paulista (`2,42 ha` / `24.200 m²`)** por padrão, com opção configurável para Alqueire Mineiro/Goiano (`4,84 ha`).
- **Transparência de privacidade, offline e termos de uso:**
  - Indicar claramente o estado **Online / Offline (manual ou automático)** e o uso de cache offline.
  - Exibir sempre a atribuição obrigatória das fontes de mapas ativas no viewport, nas exportações cartográficas e na aba *Atribuições de Dados* da janela **Sobre**.
  - Não incluir presets de serviços cujos termos proíbam acesso direto/cache offline (como Google Maps ou Bing Maps); fontes personalizadas exigem confirmação explícita do aviso de termos de uso.
