// Idioma (inglés o español), cabecera, enlace de descarga a la última versión
// publicada y animaciones al hacer scroll.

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
  download: "Windows x64 · 0.5.2",
  source: "Ver el código",
  requires: "Windows 10/11 (x64) y macOS 14+ (Apple Silicon)",
  free: "Descarga gratuita sin cuenta de GitHub",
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
  cpuTitle: "Pruebas de captura anteriores",
  cpuIdle: "Reproducción de vídeo minimizada",
  idleNote: "Uso medio de CPU con un vídeo en bucle, sin emitir ni grabar y dos muestras de 12 segundos por versión. La reproducción se pausa al ocultar la vista previa.",
  liveSpot: "Al emitir en pantalla completa, la versión de desarrollo anterior usó un 0.39 % de CPU y la nueva un 0.46 %.",
  cpuCycles: "Millones de ciclos por segundo en el hilo de captura. La mediana bajó un 36 % en tres pruebas por versión.",
  cpuTotal: "El uso total de CPU fue similar. La versión 0.5.1 usó un 0.52 % y la de desarrollo un 0.54 %. Ambas entregaron 1800 fotogramas en cada prueba de 30 segundos.",
  batteryCpu: "En una prueba independiente con batería, Phoenix usó un 1.79 % de CPU y OBS un 4.38 %. OBS mantuvo 630 FPS en la escena frente a 397 de Phoenix. Ambas emisiones entregaron 1800 fotogramas.",
  cpuNote: "Mediciones previas al lanzamiento con la compilación 8623f7e. Las pruebas anteriores usaron otras versiones.",
  raceTitle: "Pantalla completa exclusiva",
  raceMetric: "Métrica",
  raceLead: "Emitimos una escena de carreras de Direct3D 11 a 1080p60. La prueba verificó el modo de pantalla completa y el foco en cada fotograma y confirmó la presencia del coche en el vídeo recibido.",
  raceCpu: "CPU total",
  racePriv: "RAM privada",
  raceGpu: "Tiempo de GPU",
  raceFrames: "Fotogramas",
  raceFPS: "FPS de la escena",
  raceLow: "1% bajo",
  raceMethod: "Una prueba de 30 segundos por aplicación tras 12 segundos de calentamiento. Ambas emisiones superaron 150 comprobaciones visuales sin pausas de 500 ms o más. Los FPS de la escena sintética no tienen límite. Los juegos reales pueden dar resultados distintos.",
  raceConfig: "Phoenix capturó el monitor con DXGI. OBS 33.0.3 usó la captura de juego. Ambos enviaron H.264 de NVIDIA a 6000 kbps a un receptor local en el mismo portátil con i7-13700H y RTX 4060. La captura del monitor puede incluir notificaciones.",
  perfTitle: "Consumo en pantalla completa",
  perfLead: "Ambas aplicaciones entregaron 1800 fotogramas a 1080p60. Phoenix usó menos CPU, memoria y tiempo de GPU en esta prueba. OBS mantuvo más FPS en la escena.",
  benchLink: "Reproducción de vídeo · pruebas independientes",
  benchScene: "Con la versión anterior 033ea2c de Phoenix, dos pruebas con MJPEG promediaron un 1,94 % de CPU. Una con H.264 usó un 1,17 % con más tiempo de GPU. No hubo una prueba equivalente con OBS.",
  benchSoak: "En una prueba anterior de dos horas con la versión aa14c87 y la vista previa en modo ahorro se entregaron 431 893 de los 432 000 fotogramas previstos.",
  memory: "Memoria (RSS)",
  privateMem: "RAM privada",
  gpu: "Tiempo de GPU",
  cpu: "CPU total¹",
  cpuCore: "CPU (1 núcleo)",
  method: "¹ La CPU total se calcula sobre 20 procesadores lógicos. El valor por núcleo expresa el mismo trabajo respecto a un procesador lógico. Una prueba de 30 segundos por aplicación tras 12 segundos de calentamiento. La versión preliminar usó captura de monitor DXGI y OBS usó captura de juego.",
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
