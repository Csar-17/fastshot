# Contribuir a fastshot

Usa Windows x64, Rust estable con MSVC y los componentes de desarrollo de escritorio con C++ de Visual Studio. Consulta [la guía de compilación](README.md#compilar) si la terminal no encuentra el enlazador.

## Antes de proponer un cambio

Crea una rama desde `main` y limita cada solicitud de cambios a un objetivo. Conserva la edición 2024, el bucle de mensajes bloqueante y la ausencia de telemetría, hooks de teclado e inicio automático. Explica el coste de cualquier dependencia nueva y actualiza `Cargo.lock` cuando corresponda.

```powershell
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

## Verificación manual

- Selecciona en las cuatro direcciones. Prueba un segundo monitor situado a la izquierda o encima y escalas diferentes.
- Cancela con Esc, con clic derecho y con una región de 3 px de ancho. Comprueba que el portapapeles mantiene su contenido anterior.
- Comprueba el pegado en Paint, los nombres al repetir capturas y la apertura en fastview.
- Repite 20 veces y comprueba que se reemplaza el aviso, sin acumular ventanas ni objetos GDI. Verifica la pausa del temporizador y los botones de carpeta y cierre.
- Prueba un atajo ocupado, una carpeta sin permisos y el modo de solo portapapeles.

Incluye los pasos verificados y cualquier limitación en la descripción de tu propuesta. Usa imágenes sintéticas y evita adjuntar capturas del escritorio personal.
