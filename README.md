# FalseCtrlV

Aplicación de escritorio open-source con **interfaz gráfica nativa** escrita en **Rust** (`eframe`/`egui` + bandeja del sistema) que simula escritura humana real a partir de un texto cargado manualmente en la propia aplicación. Está pensada para entornos donde `Ctrl+V` está deshabilitado o bloqueado.

## Descarga directa (sin comandos ni compilar)

1. Entrá a la sección de [**Releases en GitHub**](https://github.com/andresadolfoms-max/FalseCtrlV/releases/latest).
2. Descargá `FalseCtrlV-windows-x86_64.exe` (Windows) o `FalseCtrlV-linux-x86_64` (Linux).
3. Hacé doble clic para abrir la interfaz gráfica (no requiere Rust, Node ni terminal).

## Características principales

- **Sin lectura automática del portapapeles:** la app solo escribe el texto cargado manualmente en su cuadro multilínea interno.
- **Motor de humanización:**
  - Velocidad configurable (`30–140 WPM`) y nivel de variabilidad/jitter.
  - *Dwell time* realista entre `KeyDown` y `KeyUp` (normal acotada `35–115 ms`).
  - *Flight time* con distribución log-normal derivada del WPM elegido.
  - Pausas contextuales tras espacios, palabras largas, `,`, `;`, `:`, `.`, `!`, `?`, `\n` y micro-pausas esporádicas de pensamiento.
  - Simulación opcional de errores de tipeo en teclado QWERTY español (solo letras ASCII simples, con pausa de detección `150–320 ms`, `Backspace` y corrección).
- **Soporte estricto para español y Unicode:** `ñ`, `Ñ`, `á`, `é`, `í`, `ó`, `ú`, `ü`, `¿`, `¡`, comillas y símbolos mediante `SendInput` (`KEYEVENTF_UNICODE`) en Windows.
- **Saltos de línea configurables:** `Enter` o `Shift + Enter` (previa normalización `\r\n` y `\r` → `\n`).
- **Kill-Switch no intrusivo:** por defecto `Escape`. **No** bloquea ni secuestra la tecla mientras la app está en estado `Idle`; solo se arma dinámicamente durante `Countdown` y `Typing`. Al abortar garantiza la liberación de teclas modificadoras (`Shift`, `Ctrl`, `Alt`, `Win`).
- **Bandeja del sistema (System Tray):** menú contextual con *Mostrar / Ocultar*, *Detener escritura* y *Salir*.
- **Configuración persistente:** guardada en TOML en el directorio estándar del sistema operativo (`directories`).

## Compilación

### Requisitos previos

- Rust estable (`1.95` o superior, edición `2024`).

#### Windows (Tier 1)
No se requieren librerías externas adicionales:
```powershell
cargo build --release
```

#### Linux (Tier 2 — X11)
En Ubuntu/Debian instalá las dependencias de GUI, bandeja del sistema y X11 (`enigo` usa `x11rb` en Rust puro, por lo que no requiere `libxdo-dev`):
```bash
sudo apt-get update
sudo apt-get install -y \
  pkg-config \
  libgtk-3-dev \
  libayatana-appindicator3-dev \
  libxkbcommon-dev \
  libwayland-dev \
  libx11-dev \
  libxrandr-dev \
  libxi-dev \
  libxcursor-dev \
  libgl1-mesa-dev
cargo build --release
```

## Notas de plataforma y seguridad

### Windows — UIPI (User Interface Privilege Isolation)
Por seguridad del sistema operativo, un proceso ejecutado con privilegios estándar **no puede** enviar eventos `SendInput` hacia ventanas ejecutadas como Administrador (por ejemplo, consolas elevadas o ciertas herramientas de sistema). Si eso ocurre, `SendInput` devuelve menos eventos de los esperados y FalseCtrlV lo informa de manera explícita en la interfaz.

Si necesitás escribir en una ventana estándar (navegadores, editores, IDEs no elevados), no ejecutes FalseCtrlV como Administrador.

### Linux — Restricciones de Wayland
En sesiones **Wayland** (`WAYLAND_DISPLAY` / `XDG_SESSION_TYPE=wayland`), el compositor bloquea por diseño tanto los atajos globales como la inyección de teclado hacia otras aplicaciones nativas:
- La aplicación **no se cierra ni falla**: muestra un aviso claro en la interfaz.
- Si existe XWayland (`DISPLAY`), solo podrá interactuar con ventanas XWayland.
- Para funcionalidad completa en Linux se recomienda usar una sesión **X11**. El soporte futuro para Wayland nativo se contempla mediante `uinput` (con permisos adecuados sobre `/dev/uinput`).

## Uso básico

1. Abrí **FalseCtrlV** y cargá manualmente el texto en el editor de la pestaña **Principal**.
2. Ajustá WPM, variabilidad, delay inicial (`300–5000 ms`), modo de salto de línea y atajos en **Ajustes** (se guardan automáticamente).
3. Hacé clic en el campo de texto de la ventana destino.
4. Presioná el atajo global (por defecto `Ctrl+Alt+V`) y soltá las teclas durante la cuenta regresiva.
5. Para cortar en cualquier momento, presioná la tecla Kill-Switch (por defecto `Escape`) o usá el botón **Cancelar** / el menú del System Tray.

## Desarrollo y pruebas

```bash
cargo check --all-targets
cargo test
cargo clippy --all-targets -- -D warnings
```

## Licencia

MIT
