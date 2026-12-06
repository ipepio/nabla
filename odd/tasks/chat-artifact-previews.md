# chat-artifact-previews

Estado: en curso, rama `feat/chat-artifact-previews` (base: `origin/feat/chat-artifact-previews`, commit `3b10acd`).
Alcance: hacer 100% funcional el commit remoto que añade previews de artefactos locales en el chat
(imágenes, PDF y diagramas Mermaid), sustituyendo su andamiaje (`localStorage` + `provide/inject` +
`<FilePreview>` suelto en el aside) por una preferencia real en `settings.json` y por el dock del drawer.

## Specs

- **S1** «revisa este commit remoto 3b10acd» / «el objetivo final es integrar esa rama y hacerla 100% funcional» — el commit `3b10acd` («feat(chat): preview local images, PDFs and Mermaid diagrams») es el punto de partida, no el resultado: sus piezas se integran con la arquitectura vigente (contratos, preferencias, dock) en lugar de quedarse como prototipo aislado.
- **S2** Preferencia `showChatPreviews` persistida en `settings.json` (default `true`, editable desde Settings → General, sin `localStorage` ni `provide/inject`).
- **S3** Abrir un artefacto local desde el chat usa el dock (`openFileInDrawer` sobre un pane `Files`), nunca ocultando `ToolTabs` ni secuestrando el drawer. Si la tool `files` está deshabilitada en `enabledTools`, las previews inline siguen funcionando pero el click-to-open es no-op.
- **S4** Rutas POSIX relativas al workspace o workspace-absolutas (sin soporte Windows `\`, decisión de seguridad explícita), sin mostrar tarjetas de archivos inexistentes, y MIME leído de Rust (`fsReadPreview`).
- **S5** Diagramas Mermaid solo en mensajes del asistente en v1 (sin convertir burbujas de usuario a Markdown), sincronizados con el tema claro/oscuro de Nabla, accesibles con botones `aria-pressed` y sin `v-html`.
- **S6** «Ahora tenemos que mejroar el drawer, ya que cuando hacemos preview de un file, no nos deja copiar.» — el preview del drawer permite **copiar** el contenido (texto, incluido el extraído de PDF/documentos, el resumen de archivo/base de datos y el fuente SVG), **copiar la imagen** (raster por la vía nativa del SO, SVG por rasterizado en el webview) y **copiar la ruta completa**; el clic derecho sobre cualquier imagen ofrece «Copiar imagen».

## Tasks

| ID | Tarea | Specs | Estado | Commit |
| --- | --- | --- | --- | --- |
| T1 | Slice 1: preferencia `show_chat_previews` (Rust + TS + Ajustes), `openFileInDrawer`/`setFilePreviewPath` en el dock, `App.vue` sin `localStorage`/`provide`, tests de dock | S1, S2, S3 | done | `802e17b` |
| T2 | Slice 2: `artifact-paths.ts` (parser de menciones) + `ArtifactPreviews.vue` (verificación vía `fsReadPreview`, caché incremental, Tailwind + `@lucide/vue` + `t()`) + tests | S4 | done | `9b94a37` |
| T3 | Slice 3: `mermaid-policy.ts` + `MermaidPreview.vue` + `MessageBubble.vue` (Mermaid asistente-solo, tema, `aria-pressed`) | S5 | done | `958c5ce` |
| T4 | Slice 4: documentación (`docs/ai/component-architecture.md`) + cierre del ODD + verificación completa (`node --test`, `npm run build`, `cargo test`, `cargo clippy`) | S1 | done | este commit (docs) |
| T5 | Slice 5: copiar contenido/imagen/ruta en `FilePreview.vue` (`copyActionFor` + `src/lib/clipboard.ts` + `fs_copy_image_to_clipboard`) y «Copiar imagen» en `AppContextMenu.vue` | S2, S3 | done | `b3ab8f2` |

## Log

- **L1** Decisiones de diseño acordadas con el orquestador antes de tocar código:
  - La preferencia vive en `settings.json` como `show_chat_previews` (camelCase `showChatPreviews`) y
    sigue el patrón de `showReasoning`/`queueMessages`: default **ON** (`default_true`). El motivo es el
    precedente interno del repo, no una imposibilidad técnica: las preferencias de **render pasivo local**
    (`showReasoning`, `queueMessages`) viajan encendidas, mientras que las **capacidades de red o
    ejecución** (`web_search`, `terminal`, `browser`) viajan apagadas. Una preview de un archivo del
    propio workspace es lo primero. Queda sujeto a cambio si el maintainer prefiere opt-in explícito.
  - Sin soporte de rutas Windows (`\`): el parser y `openArtifact` trabajan solo con segmentos POSIX
    separados por `/`, así que un nombre con `\` es un rechazo explícito, no una ruta relativa.
  - Mermaid solo en mensajes del asistente en v1: convertir la burbuja del humano a Markdown cambiaría
    lo que el humano escribió y es alcance de otro slice.
  - El click-to-open no secuestra el drawer: `openArtifact` → `openFileInDrawer`, que reutiliza o crea un
    pane `Files` con `previewPath`. `setFilePreviewPath(tabId, paneId, null)` es el único escritor de ese
    contexto y se llama al cerrar la preview, para que un segundo clic sobre el mismo archivo la reabra.
  - La tool `files` deshabilitada no rompe nada: las previews inline dependen de la preferencia, no del
    dock; el click simplemente no hace nada (`openFileInDrawer` responde `null`).
- **L2** Slice 1 revisado por `glm` y el orquestador; cuatro ajustes aplicados antes del Slice 2:
  (a) `openArtifact` solo abre el drawer si `openFileInDrawer` devuelve un tab (y no hace nada con `files`
  deshabilitada); (b) la selección del árbol en `FilesTool` viaja al dock (`previewChange`) y vuelve como
  prop, con early-return en el `watch` cuando el valor ya es el seleccionado, para no forzar el modo
  expandido tras un clic local; (c) el caso 3 de `openFileInDrawer` escribe el `rootPath` antes del
  `previewPath` cuando el pane nuevo no apunta a la raíz pedida; (d) `Cargo.lock` se restaura tras
  `cargo test` para no arrastrar el drift `0.4.7 → 0.4.8` de `d7ac801`.
- **L3** Slice 2: el parser de `artifact-paths.ts` se reescribió sobre el del commit original. Los
  *inline code spans* **no** se eliminan (son la forma más común de citar un archivo generado): se
  extraen como una mención completa, lo que además conserva rutas con espacios. Las vallas de código sí
  se descartan, con un parser que empareja el carácter de apertura (```` ``` ```` vs `~~~`), acepta
  *info string* (` ```mermaid `) y no se traga el resto de la línea cuando la valla abre y cierra en la
  misma línea. Los candidatos se ordenan por índice de aparición (los links Markdown enmascaran su rango
  para que el escaneo de rutas sueltas no los repita), se decodifican **una sola vez** y se validan
  antes y después de decodificar. El chequeo de dotfiles corre sobre el `relPath` ya recortado contra el
  workspace, para que un workspace bajo `~/.config` siga funcionando. Extensiones: `.png`, `.jpg`,
  `.jpeg`, `.gif`, `.webp`, `.pdf` (`.svg` fuera de v1).
- **L4** Slice 2: `ArtifactPreviews.vue` dejó de ser un componente con CSS inventado y emojis. Rust es
  el único testigo (`fsReadPreview`): solo se dibuja tarjeta para `kind === "image"` (sin
  `image/svg+xml`) o `kind === "pdf"`, así que una ruta inexistente, un directorio o un archivo
  demasiado grande nunca se convierten en un botón. La caché es incremental por `root + "\0" + relPath`,
  **no** cachea fallos (una ruta puede no existir todavía durante el streaming) y revoca cada blob URL
  cuando su ruta sale del texto, cambia el workspace o se apaga la preferencia.
- **L5** Slice 3, decisiones registradas:
  - **Asimetría deliberada entre Mermaid y las tarjetas.** `ArtifactPreviews` se queda en **ambas**
    burbujas (user y assistant): solo lee el texto y dibuja tarjetas verificadas, sin reescribir lo que el
    humano escribió, así que una ruta pegada por el humano también es útil. Mermaid, en cambio, es
    **asistente-solo** en v1 (S5): convertir la burbuja del usuario a Markdown cambiaría el texto que el
    humano escribió, y eso es alcance de otro slice. `userHasMermaid` se elimina por completo.
  - **Política Mermaid = listas de formas, no de palabras.** El filtro genérico `<tag>` se sustituye por
    una lista curada de etiquetas peligrosas + `on*=`, para no rechazar `Result<T, E>`; `click` solo como
    directiva al inicio de línea (no en `A[Click here]`); `data:` solo en forma URI MIME (no en
    `A[data: 42%]`); se borra el regex ruidoso de comentarios (`%% tema oscuro` pasa) y el frontmatter se
    detecta con `\s*` para que una línea en blanco inicial no haga bypass. `@{`/`@(`/`@:`/`@[` se
    mantienen como deny conservador documentado.
  - **Triple defensa, en capas**: (1) `canPreviewMermaid` decide si el diagrama puede dibujarse; (2)
    Mermaid se inicializa con `securityLevel: "strict"` y `htmlLabels: false`; (3) el SVG se pinta como
    `<img>` desde un blob URL, donde el script no corre. No hay `v-html` en ninguna capa.
  - **`aria-pressed` en vez de `tablist`.** El selector Diagrama/Código son dos `Button variant="ghost"
    size="xs"` independientes con `:aria-pressed`; no hay paneles de pestaña ni foco atrapado, y el
    fallback de error muestra el `CodeBlock` directamente (un botón "Diagrama" muerto sería peor).
  - **Un solo Mermaid para todo el chat.** El import dinámico y `configureMermaid(dark)` viven en el
    bloque `<script lang="ts">` de módulo: una carga compartida y una `initialize` por cambio real de
    tema. Al cambiar de tema solo se re-renderiza si el diagrama no había fallado.
  - **Fix del Slice 2 (`ArtifactPreviews`)**: `generation` ya NO se incrementa en cada cambio de
    `signature`, solo en `clearAll()`/desmontaje. Antes, un `./a.png` en vuelo se descartaba al llegar
    `./b.png` y `pending` impedía volver a pedirlo: la tarjeta no aparecía nunca durante el streaming.
    Ahora cada `await` comprueba `disposed || current !== generation || !order.includes(key)`, el blob
    sobrante se revoca, y `finally` solo limpia `pending` si la generación no cambió.
  - **Fix de `stripFences`**: una valla multilínea solo abre al inicio de línea (`^[ \t]*`); en mitad de
    frase un ``` `` ``` solo cuenta si cierra en esa misma línea (` ```code``` `). Así «usa ``` para
    código ./plots/a.png» conserva la mención, mientras una valla sin cerrar al inicio de línea sigue
    tragándose el resto del mensaje.
- **L6** Último pase antes de la revisión de `glm`, con cuatro correcciones y un test que medía otra cosa:
  - **`uid` de diagrama único a nivel de módulo.** Era `nabla-mermaid-${currentId}-${Date.now()}`; dos
    diagramas montando en el mismo milisegundo podían compartir id (Mermaid escribe ese id dentro del
    SVG). Ahora es un contador monótono (`nextDiagramSeq`) compartido por toda la app.
  - **Cola serializada de render.** `initialize` y `render` son estado global dentro de la librería, así
    que dos previews montando a la vez —o un cambio de tema durante un render— podían interleavarse dentro
    de Mermaid. `enqueueRender` encadena `configureMermaid(dark) + render(uid, source)` con
    `.then(run, run)`: un render que falla se entrega a quien lo espera y no rompe la cola para el
    siguiente.
  - **Cambiar de tema ya no saca al humano de la vista `code`.** `render({ resetView })` solo vuelve a
    `"diagram"` en `onMounted` y al cambiar `props.source`; el `watch(isDark)` pasa `resetView: false`.
    El fallback de error sigue poniendo `view = "code"` para mostrar el fuente.
  - **`mermaidLoader` recuperable.** Un fallo al cargar el chunk dejaba la promesa rechazada cacheada para
    siempre; ahora `.catch` limpia `mermaidLoader` y relanza, así el siguiente preview reintenta (un
    arranque sin red no deja el chat sin diagramas para toda la sesión).
  - **Test que pasaba por la razón equivocada.** El caso `erDiagram\n A:{(string)}` se rechazaba porque
    `erDiagram` no está en `ALLOWED_DIAGRAM_TYPES`, no por `/@[{(:]/`. Sustituido por tres casos sobre
    `graph TD;` (`A@{ … }`, `A@(x)`, `A@:x`, todos rechazados) más un control `graph TD;\n A[x] --> B;` que
    pasa: así el rechazo solo puede venir del patrón.
- **L7** Verificación completa de esta pasada, con la salida observada:
  - `node --test tests/` → `tests 270 · suites 9 · pass 270 · fail 0 · skipped 0 · duration_ms 1053`.
  - `npm run build` → `vue-tsc --noEmit && vite build` OK, `✓ built in 803ms` (solo el aviso preexistente
    de chunks >500 kB).
  - `cargo test` en `src-tauri` → `601 passed; 0 failed; 3 ignored`. **Honestidad:** la primera ejecución
    falló en `cli::tests::auth_check_many_marks_a_timed_out_provider_unknown_without_failing_the_rest`; el
    test aislado pasó y la suite completa volvió a pasar, así que es sensible a la carga del entorno y no
    guarda relación con este cambio (no se tocó `cli.rs`).
  - `cargo clippy` en `src-tauri` (sin `--all-targets`) → `Finished`, con **2 warnings preexistentes** que
    no se tocan aquí: `commands.rs:1284` (`too_many_arguments`) y `store.rs:999` (`collapsible_if`).
  - `git restore src-tauri/Cargo.lock` tras `cargo`: el drift `0.4.7 → 0.4.8` de `d7ac801` no se arrastra.
  - Barrido de leftovers en `src/`: 0 matches de `artifacts-enabled`, `artifact-toggle`, `tempDiv`,
    `artifactsEnabled`, `--surface-bg`, `--border-color`, `var(--bg`, `userHasMermaid`, `📄`, `🖼️`; 0 de
    `localStorage` y `display: 'none'` en `App.vue`. Único `role="tablist"` restante:
    `src/components/tools/BrowserTabs.vue` (pestañas reales del navegador embebido, ajeno a esta feature y
    no tocado aquí).
- **L8** Slice 5 (S6), pedido del maintainer tras probar la rama: «cuando hacemos preview de un file, no
  nos deja copiar». Decisiones y correcciones registradas:
  - **Copiar no es una acción, son tres.** `copyActionFor` (`src/components/tools/file-preview.ts`) es una
    función pura: `"text"`, `"image-rust"`, `"image-fallback"` o `null`. La vista no adivina, y los casos
    quedan testeados en Node sin portapapeles. `formatPreviewCopyText` copia **lo que se ve** (JSON
    pretty, fuente SVG, resumen legible de archivo o base de datos en vez del JSON crudo de Rust).
  - **Vía nativa sin crates nuevos.** `fs_copy_image_to_clipboard` → `validate_copyable_raster_image`
    (contención, no directorio, raster, `IMAGE_LIMIT` ya existente) → `osascript -l JavaScript` con JXA
    `ObjC.import('AppKit')` y `NSPasteboard`, argv-only y con `--` antes del path. Funciona porque la app
    es ad-hoc signed y sin App Sandbox: un build sandboxeado o de App Store tendría que escribir el
    pasteboard desde la app (o llevar entitlement). Fuera de macOS el comando devuelve `Err` y el frontend
    cae al fallback sin parsear el string.
  - **SVG nunca va por la vía nativa.** Rust lo rechaza a propósito (es un documento, no un bitmap) y el
    webview lo rasteriza a PNG (`canvas.toBlob`) — mismo camino que usa el fallback raster cuando la vía
    nativa no está disponible.
  - **El fallback no inspecciona el error.** `copyWorkspaceImageToClipboard` trata cualquier fallo como
    «no hay vía nativa» y rasteriza el blob; ninguna cadena de error del comando llega a la UI.
  - **`ClipboardItem` se construye de forma síncrona**, dentro del gesto de usuario, con la promesa de
    decodificación dentro: WKWebView/Safari rechazan una escritura cuyo item se crea después de un `await`.
  - **«Copiar ruta» siempre visible**, incluso para un archivo demasiado grande o no previsualizable:
    nombrar el archivo no depende de lo que Rust haya podido leer. El botón de contenido/imagen, en
    cambio, se oculta cuando no hay nada que copiar (`copyActionFor` → `null`), nunca un botón muerto.
  - **`data-copy-workspace` / `data-copy-rel-path`** en el `<img>` de `FilePreview.vue` y de
    `ArtifactPreviews.vue`: así `AppContextMenu.vue` puede ofrecer «Copiar imagen» por la vía nativa.
    **Corrección tras el OK de `glm`**: en `FilePreview.vue` esos atributos se omiten cuando
    `isSvgImage` (`:data-copy-workspace="isSvgImage ? undefined : rootPath"`). Un SVG así no pasa por el
    `await` de Rust —que lo rechaza por diseño— y el clic derecho entra directo al rasterizado del
    webview con el gesto de usuario todavía vivo, que es lo que `ClipboardItem` exige en WKWebView.
  - **Corrección tras el OK de `glm` (JXA)**: el script comprueba el propio pasteboard
    (`if (!pb || pb.isNil()) throw new Error('pasteboard unavailable');`) antes de escribir. Sin esa
    guarda, un pasteboard no disponible fallaba con un error opaco de `clearContents` en mitad del
    script.
  - **Fuera de este slice**: «Copiar imagen» para los diagramas de `MermaidPreview.vue`. El menú ya
    funciona ahí por el fallback web (el `<img>` no lleva atributos de workspace), pero el tratamiento
    dedicado del diagrama queda anotado como tarea futura y no se tocó `MermaidPreview.vue`.
- **L9** Verificación del Slice 5, salida observada:
  - `node --test tests/` → `tests 280 · suites 9 · pass 280 · fail 0 · skipped 0 · duration_ms 1295`.
  - `npm run build` → `vue-tsc --noEmit && vite build` OK, `✓ built in 879ms`.
  - `cargo test --lib workspace` → `58 passed; 0 failed; 550 filtered out` (incluye los 4 tests nuevos de
    `validate_copyable_raster_image`; ningún test invoca `osascript`).
  - `cargo clippy` → `Finished`, con los **2 warnings preexistentes** de `commands.rs:1284` y
    `store.rs:999`; código nuevo sin avisos.
  - `git restore src-tauri/Cargo.lock` tras `cargo`, para no arrastrar el drift `0.4.7 → 0.4.8`.
