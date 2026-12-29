# fastshot

Capturas de región, ventana y pantalla para Windows 10 y 11 x64. Pulsa **Alt + Shift + S** para congelar el escritorio. La imagen elegida se copia al portapapeles y, por defecto, se guarda en PNG. Puedes usarlo en teclados compactos sin Impr Pant.

![Aviso de fastshot con una imagen de prueba, las dimensiones y el enlace para abrir la carpeta](assets/preview.png)

## Uso rápido

> **Nota sobre Windows SmartScreen:** los ejecutables de *Releases* no incluyen firma digital comercial, por lo que Windows puede mostrar una advertencia al abrirlos por primera vez (*Más información → Ejecutar de todas formas*). El código fuente completo está disponible en este repositorio si prefieres compilarlo tú mismo.

1. Ejecuta `fastshot.exe`. Su icono aparece en el área de notificación de Windows.
2. Pulsa el atajo, haz clic en el icono o ejecuta `fastshot.exe --capture`. Si ya está abierto, la segunda instancia envía la solicitud a la primera y termina.
3. Arrastra el botón izquierdo para capturar una región o elige otro modo en la barra superior. El rótulo muestra el tamaño en píxeles físicos.
4. Pega con **Ctrl + V** o haz clic en la vista previa para abrir la captura. El aviso aparece en el monitor del puntero, se reemplaza con cada captura y pausa su temporizador al pasar el puntero por encima. El contador se reinicia al salir.
5. En el aviso puedes usar **Fijar** para mantener la imagen flotando en pantalla, **Editar** para abrirla directamente en modo edición, **Abrir carpeta** para localizar el PNG en el Explorador o **×** para descartar el aviso. Desde el menú del icono también puedes volver a abrir o **Fijar última captura**.

El menú contextual permite cambiar el atajo al instante, activar o desactivar el guardado, abrir la configuración y salir. Los ajustes del menú se guardan al aplicarlos. Si una combinación está ocupada, elige otra en la bandeja. El programa conserva el atajo activo cuando falla un cambio.

## Modos de captura · v0.1.2

![Barra de fastshot con Región seleccionada](assets/mode-bar.png)

La barra se centra en el monitor del puntero. Pasa el ratón sobre un botón para ver su nombre y atajo. Las teclas de modo funcionan solo mientras seleccionas y reutilizan la misma imagen congelada.

| Tecla | Modo | Cómo capturar |
|---|---|---|
| **1** | Región | Es el modo inicial. Arrastra y suelta. La barra se oculta al iniciar el arrastre. Si algún lado mide menos de 4 px, se cancela la selección. |
| **2** | Ventana | Apunta a una ventana y haz clic en el rectángulo resaltado. Se recorta el escritorio visible, por lo que las partes cubiertas por otras ventanas siguen cubiertas. |
| **3** | Pantalla completa | Haz clic en el monitor que quieras capturar. Con varios monitores, pulsa **Todas** para capturar el escritorio virtual completo. |
| **Esc** | Cancelar | También puedes usar el clic derecho o **×**. El portapapeles se conserva. |

## Ventanas fijadas (*Pin to screen*)

Pulsa **Fijar** en el aviso flotante o **Fijar última captura** en el menú de la bandeja para fijar una captura en pantalla con un borde fino en verde agua y sin consumir CPU en reposo. Puedes tener varias capturas fijadas simultáneamente e interactuar con cada una por separado:

- **Mover:** arrastra con el botón izquierdo libremente por todo el escritorio virtual (incluidas coordenadas negativas en multimonitor).
- **Escalar:** gira la rueda del ratón para redimensionar de `0.25x` a `4.0x` manteniendo la relación de aspecto.
- **Opacidad:** usa **Ctrl + rueda** para ajustar entre `40 %` y `100 %`.
- **Cerrar:** pasa el ratón por encima para mostrar el botón discreto **×**, pulsa **Esc** cuando la ventana fijada tenga el foco o elige **Cerrar** en su menú contextual.
- **Menú contextual (clic derecho):** ofrece **Copiar imagen**, **Abrir en fastview**, **Editar en fastview**, el submenú **Opacidad** (`100 %`, `80 %`, `60 %`) y **Cerrar**.

## Integración con fastview

Para probar ambos programas desde sus repositorios hermanos, ejecuta esto en PowerShell desde el directorio de fastshot después de compilar ambos ejecutables.

```powershell
Copy-Item -LiteralPath ..\fastview\target\release\fastview.exe -Destination .\target\release\fastview.exe
.\target\release\fastshot.exe --capture
```

Selecciona una región y pulsa la miniatura para abrir, o pulsa **Editar** para iniciar `fastview.exe --edit "<ruta>"`. El visor solo se inicia cuando solicitas abrir o editar la imagen. El orden de búsqueda es `viewer_path`, `fastview.exe` junto a fastshot, los directorios de `PATH` y, por último, la aplicación de Windows asociada a PNG como respaldo del sistema (incluyendo **Editar** si no se encuentra `fastview`).

También puedes dejar los binarios separados y poner una ruta absoluta en la configuración, por ejemplo `viewer_path = 'E:\proyectos-rust\fastview\target\release\fastview.exe'`. Las comillas simples de TOML conservan las barras invertidas.

## Configuración y privacidad

El primer arranque crea `%APPDATA%\fastshot\config.toml`. Para el **modo portable**, crea un archivo vacío llamado `portable` sin extensión junto a `fastshot.exe` antes de iniciarlo. En ese modo se usa `config.toml` en la misma carpeta del ejecutable. Elige una ubicación que permita escribir.

```toml
hotkey = "Alt+Shift+S"
save_to_disk = true
save_dir = ""
viewer_path = ""
toast_duration_secs = 5
open_mode = "toast_click"
```

- Reinicia fastshot después de editar el TOML manualmente. Los cambios hechos desde el menú son inmediatos. Si el archivo no se puede leer o interpretar, se desactiva el guardado por precaución hasta que se corrija y reinicie.
- El menú ofrece `Alt+Shift+S`, `Ctrl+Alt+S`, `Ctrl+Shift+X`, `Ctrl+Shift+A` y `PrintScreen`. En el archivo se pueden combinar Ctrl, Alt, Shift y Win con una letra, un dígito, una tecla de función o Impr Pant. Windows puede reservar algunas combinaciones.
- Con `save_dir` vacío se usa la carpeta de capturas definida por Windows, incluso si está redirigida. Si no se localiza se intenta `Pictures\Screenshots` desde Imágenes o el perfil de usuario. Para cambiarla se recomienda una ruta absoluta.
- Los archivos se publican como `fastshot_YYYY-MM-DD_HH-MM-SS.png` con hora local. Las colisiones reciben sufijos `-1`, `-2` y sucesivos. Una escritura fallida descarta el temporal. Los errores de disco y portapapeles se avisan por separado en la bandeja.
- Con `save_to_disk = false` se conserva solo la última selección en memoria además del portapapeles. **Abrir carpeta** abre la carpeta configurada. Al pedir abrir o editar la imagen desde el aviso, una ventana fijada o la bandeja se escribe un PNG en `%TEMP%\fastshot\`.
- Al arrancar y al salir limpiamente, `fastshot` limpia automáticamente `%TEMP%\fastshot\` eliminando únicamente archivos propios `fastshot_*.png` con más de **24 horas** de antigüedad, sin tocar subcarpetas ni otros archivos, ignorando archivos bloqueados y respetando el archivo activo del aviso actual durante la sesión.
- `toast_duration_secs` se expresa en segundos enteros positivos. La v0.1 admite únicamente `open_mode = "toast_click"`.

Fastshot no inicia conexiones de red, no se instala al inicio de Windows y no usa hooks de teclado. Registra el atajo con `RegisterHotKey` y espera mensajes con `GetMessageW`. El escritorio completo se mantiene en memoria solo durante la selección. El portapapeles de Windows y las carpetas que elijas pueden tener sus propias políticas de historial o sincronización.

## Compilar

Requiere Rust estable con destino `x86_64-pc-windows-msvc`, Visual Studio Build Tools con desarrollo para escritorio en C++ y el SDK de Windows. Probado con Rust 1.100.1 y MSVC 14.44.35207. Si falta `link.exe`, abre **x64 Native Tools Command Prompt for VS 2022** o inicia en PowerShell una consola con el entorno de compilación cargado.

```powershell
cmd.exe /k 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat"'
```

Desde la raíz del repositorio, ejecuta lo siguiente en la consola de desarrollo.

```text
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

El resultado es `target\release\fastshot.exe`. La configuración local de Cargo enlaza el runtime de MSVC de forma estática en x64. El binario incluye el icono y usa Win32 y GDI para la interfaz, CF_DIB para el portapapeles e `image` con soporte exclusivo de PNG para guardar.

## Límites de la v0.1

La captura GDI es de 8 bits por canal. Algunas superficies protegidas, escritorios seguros y contenidos HDR pueden aparecer negros o con colores diferentes. La codificación y la escritura en disco se realizan en el hilo de interfaz, por lo que un recorte grande o un destino lento pueden demorar el siguiente atajo. El programa permanece en la bandeja después de usar `--capture`. Para cerrarlo, selecciona **Salir**.

Consulta [CONTRIBUTING.md](CONTRIBUTING.md) para las pruebas manuales. Distribuido bajo la [licencia MIT](LICENSE).

## Otras herramientas de la suite

- [`fastview`](https://github.com/Csar-17/fastview) — visor de imágenes ligero (`glow`).
- [`cleanboot`](https://github.com/Csar-17/cleanboot) — gestor reversible de inicio, tareas y servicios.
- [`linkpull`](https://github.com/Csar-17/linkpull) — descargador de vídeo/audio sobre `yt-dlp` y `ffmpeg`.
- [`logpeek`](https://github.com/Csar-17/logpeek) — visor de logs pesados *(en pausa en `v0.1.0`)*.
