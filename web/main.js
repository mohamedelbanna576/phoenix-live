// Idioma (inglés o español), cabecera, enlace de descarga a la última versión
// publicada y animaciones al hacer scroll.

const REPO = "mohamedelbanna576/phoenix-live";
const root = document.documentElement;

const ES = {
  navLabel: "Secciones",
  navFeatures: "Funciones",
  navPerf: "Rendimiento",
  language: "Idioma",
  downloadShort: "Descargar",
  destinations: "Destinos",
  live: "En directo",
  title: "Emite en todas partes a la vez.",
  lead: "Una app nativa para Windows y macOS para emitir en YouTube, Twitch, Kick, TikTok, Instagram, X y Facebook al mismo tiempo. Rápida, ligera y en Rust.",
  download: "Descargar Phoenix Live",
  source: "Ver el código",
  version: "Versión",
  requires: "Windows 10/11 (x64) y macOS 14+ (Apple Silicon)",
  free: "Requiere acceso en GitHub",
  shotAlt: "Phoenix Live con un lienzo horizontal y otro vertical, emitiendo a YouTube, Twitch, Kick y TikTok",
  featuresTitle: "Qué hace",
  f1t: "Multistream",
  f1: "Todos los destinos reciben la misma codificación. Si uno se cae, se reconecta solo y el resto sigue.",
  f2t: "Horizontal y vertical",
  f2: "Un segundo lienzo 9:16 con su propia disposición para TikTok, Instagram y Shorts, a la vez.",
  f3t: "Twitch y YouTube integrados",
  f3: "Emite con una clave. Con OAuth configurado, conecta ambos chats y gestiona el título y la categoría desde la app.",
  f4t: "El chat en pantalla",
  f4: "Muestra los últimos mensajes en el directo, o haz clic en uno para destacarlo con la foto de su autor.",
  f5t: "Sin croma",
  f5: "En macOS, elimina el fondo de la cámara sin pantalla verde ni plugins adicionales.",
  f6t: "Grabaciones a prueba de cortes",
  f6: "Elige «Igual que la emisión» para grabar en MP4 sin codificar dos veces. El archivo se abre aunque se apague el equipo.",
  perfTitle: "Ligera por diseño",
  perfLead: "La prueba de la versión 0.4.0 usó captura de pantalla, micro, logo y texto a 1080p30. Los tamaños del logo eran distintos. En la 0.4.1, la conversión de fotogramas tardó un 39,8 % menos en otra prueba con AVX2. Aún falta medir de nuevo el uso total de CPU.",
  benchLink: "Cómo medimos el rendimiento ↗",
  memory: "Memoria (RSS)",
  privateMem: "RAM privada",
  gpu: "Tiempo de GPU",
  cpu: "Tiempo de CPU¹",
  appSize: "Tamaño",
  method: "¹ Con 20 procesadores lógicos, 360 y 130 ms por segundo equivalen al 1,80 % y al 0,65 % del tiempo de CPU disponible. Medido en Windows 11 (Core i7-13700H, RTX 4060 Laptop GPU), H.264 NVENC 1080p30 a 6000 kbps CBR hacia un servidor RTMP local, media de 60 segundos (2.129 fotogramas cada uno).",
  license: "Software libre bajo la GPL-3.0.",
  projectBy: "hecho para creadores",
  sourceCode: "Código fuente",
  termsLink: "Términos adicionales",
  trademarksLink: "Marcas",
  thirdParty: "Licencias de terceros",
  thanks: "Gracias a OBS Studio por abrir el camino.",
  trademarks: "Los logos de las plataformas son marcas de sus propietarios.",
  releases: "Versiones",
  licenseLink: "Licencia",
};

// El inglés es el que trae el HTML: se guarda al cargar para poder volver a él.
const EN = {};
const EN_ALT = {};
const EN_LABEL = {};
for (const el of document.querySelectorAll("[data-i18n]")) EN[el.dataset.i18n] ??= el.textContent;
for (const el of document.querySelectorAll("[data-i18n-alt]")) EN_ALT[el.dataset.i18nAlt] = el.alt;
for (const el of document.querySelectorAll("[data-i18n-label]")) EN_LABEL[el.dataset.i18nLabel] = el.getAttribute("aria-label");
const EN_TITLE = document.title;
const langButtons = document.querySelectorAll(".lang-switch button");

function setLanguage(lang) {
  const es = lang === "es";
  root.lang = lang;
  root.dataset.lang = lang;
  document.title = es ? "Phoenix Live — Emite en todas partes a la vez" : EN_TITLE;
  for (const el of document.querySelectorAll("[data-i18n]")) {
    el.textContent = (es && ES[el.dataset.i18n]) || EN[el.dataset.i18n];
  }
  for (const el of document.querySelectorAll("[data-i18n-alt]")) {
    el.alt = (es && ES[el.dataset.i18nAlt]) || EN_ALT[el.dataset.i18nAlt];
  }
  for (const el of document.querySelectorAll("[data-i18n-label]")) {
    el.setAttribute("aria-label", (es && ES[el.dataset.i18nLabel]) || EN_LABEL[el.dataset.i18nLabel]);
  }
  for (const button of langButtons) button.setAttribute("aria-pressed", String(button.dataset.lang === lang));
  document.dispatchEvent(new Event("langchange"));
}

// El script del <head> ya eligió el idioma y, si es español, ocultó la página.
setLanguage(root.dataset.lang === "es" ? "es" : "en");
root.classList.remove("i18n-pending");

for (const button of langButtons) {
  button.addEventListener("click", () => {
    try {
      localStorage.setItem("lang", button.dataset.lang);
    } catch {}
    setLanguage(button.dataset.lang);
  });
}

// La cabecera es transparente sobre la portada y se vuelve opaca al bajar.
const header = document.querySelector("[data-top]");
const updateHeader = () => header.classList.toggle("scrolled", scrollY > 8);
addEventListener("scroll", updateHeader, { passive: true });
updateHeader();

// Sin un paquete compatible, conservar el enlace a la lista de versiones.
function downloadAsset(assets) {
  const ua = navigator.userAgent;
  if (/Android|Mobile|iPhone|iPad|iPod/i.test(ua)) return;
  if (/Windows NT/i.test(ua)) {
    return assets.find((a) => a.name.endsWith("-windows-x64.zip"))
      ?? assets.find((a) => a.name === "PhoenixLive.exe");
  }
  if (/Macintosh/i.test(ua) && navigator.maxTouchPoints <= 1) {
    return assets.find((a) => a.name.endsWith("-macos-arm64.zip"));
  }
}

fetch(`https://api.github.com/repos/${REPO}/releases/latest`, { headers: { Accept: "application/vnd.github+json" } })
  .then((res) => (res.ok ? res.json() : null))
  .then((release) => {
    if (!release?.tag_name || !Array.isArray(release.assets)) return;
    const asset = downloadAsset(release.assets);
    if (asset?.browser_download_url) {
      for (const a of document.querySelectorAll("[data-download]")) a.href = asset.browser_download_url;
    }
    const version = document.querySelector("[data-version]");
    version.textContent = release.tag_name.replace(/^v/, "");
    version.parentElement.hidden = false;
  })
  .catch(() => {});

// Animaciones al hacer scroll: cada bloque entra una sola vez.
const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;

// Orden de encendido de los píxeles de cada icono: en diagonal desde arriba a la izquierda.
for (const icon of document.querySelectorAll(".px")) {
  for (const rect of icon.querySelectorAll("rect")) {
    rect.style.setProperty("--p", Number(rect.getAttribute("x")) + Number(rect.getAttribute("y")));
  }
}
document.querySelectorAll("[data-reveal-children] > *").forEach((el, i) => el.style.setProperty("--delay", `${(i % 3) * 110}ms`));
document.querySelectorAll(".metrics .metric").forEach((metric, row) => metric.style.setProperty("--row", row));

const targets = document.querySelectorAll("[data-reveal], [data-reveal-children] > *");
if (reduced || !("IntersectionObserver" in window)) {
  targets.forEach((el) => el.classList.add("in"));
} else {
  root.classList.add("js");
  const observer = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        if (!entry.isIntersecting) continue;
        entry.target.classList.add("in");
        observer.unobserve(entry.target);
      }
    },
    { rootMargin: "0px 0px -12% 0px", threshold: 0 },
  );
  targets.forEach((el) => observer.observe(el));
}
