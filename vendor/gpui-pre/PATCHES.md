# gpui-pre 0.3.12 parcheado

Copia de `gpui-pre` 0.3.12 (crates.io) con dos cambios de rendimiento. SÃ³lo incluye lo
necesario para compilar la librerÃ­a (sin ejemplos, tests ni benchmarks). Archivos tocados:
`src/tab_stop.rs`, `src/view.rs`, `src/window.rs` y `src/text_system/line_layout.rs`.

## 1. Registro de elementos enfocables (`tab_stop.rs`)

Cada elemento que sigue un `FocusHandle` (todos los `Button` de gpui-component, inputs,
sliders, switchesâ€¦) se registra en el `TabStopMap` de la ventana en **cada frame**, tambiÃ©n
los de las vistas cacheadas, que se repiten desde el frame anterior. El original insertaba
cada uno en un `SumTree` ordenado (`insert_or_replace`), aunque ese orden sÃ³lo se consulta
al pulsar Tab. En Phoenix Live eso era ~la mitad de la CPU de cada repintado.

Ahora el registro sÃ³lo aÃ±ade el nodo a un `Vec` y `next`/`prev` ordenan bajo demanda.
El resultado de `next`, `prev` y `tab_stop_count` es el mismo (comprobado con una prueba
diferencial aleatoria contra la implementaciÃ³n original: grupos, handles repetidos y
repeticiÃ³n de frames).

Medido con `cargo test --release ui_frame_costs -- --ignored --nocapture`:
frame del preview 250 â†’ 156 Âµs; vÃºmetros 245 â†’ 155 Âµs.

## 2. Vistas cacheadas anidadas (`view.rs`, `window.rs`, `line_layout.rs`)

Al rehacer una vista cacheada, GPUI forzaba `refreshing` en toda su descendencia: las
vistas cacheadas que contenÃ­a se rehacÃ­an siempre, aunque no hubieran cambiado. Por eso
el panel inferior de Phoenix Live, cuyas cinco columnas son vistas cacheadas, las rehacÃ­a
todas cuando cambiaba una sola (los kbps de los destinos, cada segundo en directo).

La causa era de contabilidad: el estado de una vista cacheada guarda sus rangos (hitboxes,
dispatch tree, layouts de texto, operaciones de escenaâ€¦) en Ã­ndices del frame en que se
preparÃ³. Si su contenedor se reutiliza, esos datos se copian a otra posiciÃ³n del frame
siguiente y los Ã­ndices guardados quedan obsoletos.

Ahora:

- Al reutilizar un tramo (`Window::reuse_prepaint` / `reuse_paint`), los estados de las
  vistas cacheadas que contiene se trasladan a la copia (todos los Ã­ndices se desplazan
  igual porque la copia es contigua). Si alguna longitud no cuadra (p. ej. cambiÃ³ la
  generaciÃ³n de fuentes), no se trasladan y la vista se reharÃ¡.
- Dentro de una vista que se rehace, una cacheada se reutiliza sÃ³lo si no estÃ¡ sucia, su
  clave (bounds, mÃ¡scara, estilo de texto, opacidad) es la misma y sus rangos de prepaint
  y de paint son del frame anterior (`drawn_at` / `painted_at`). Fuera de ese caso, como
  antes.

Lo comprueban los tests `live_tick_only_rebuilds_the_live_stats` (sÃ³lo se rehacen las
columnas que cambian) y `a_reused_dock_column_keeps_its_clicks` (una columna reutilizada
mientras se rehace el panel sigue recibiendo clics y abre su menÃº).

## 3. Window control hitboxes in cached views (`window.rs`)

`PaintIndex` and `Window::reuse_paint` now preserve `window_control_hitboxes`
(`Drag`, `Min`, `Max`, `Close`) when reusing cached views such as the title bar
(they are pushed during `Interactivity::paint`). On Windows,
`on_hit_test_window_control` also evaluates the live cursor position so `WM_NCHITTEST`
(window dragging, minimize, maximize, and close) responds immediately without 1-frame lag.

## Al actualizar gpui-kit

Si gpui-kit pasa a otra versiÃ³n de `gpui-pre`, el parche deja de aplicarse (cargo avisa de
que no se usa). Borra `vendor/gpui-pre` y la secciÃ³n `[patch.crates-io]` de `Cargo.toml`, o
vuelve a copiar la nueva versiÃ³n y aplica de nuevo los cambios (buscan Â«Phoenix LiveÂ» en los
comentarios de `view.rs`, `window.rs` y `line_layout.rs`, y `tab_stop.rs` entero).
