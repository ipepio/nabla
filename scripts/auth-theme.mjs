// Linux desktop tools cannot resolve webview CSS variables. Resolve the same
// palette at package time. Only validated colors enter the generated assets.
import { readFileSync } from "node:fs";

function palette(mode, env) {
  const source = readFileSync(new URL("../src/assets/index.css", import.meta.url), "utf8");
  const block = source.match(mode === "light" ? /:root\s*\{([^}]+)\}/ : /\.dark\s*\{([^}]+)\}/)?.[1];
  const tokens = new Map(Array.from(block?.matchAll(/--([\w-]+):\s*(#[\da-f]{6});/gi) ?? [], m => [m[1], m[2]]));
  return name => {
    const suffix = name.toUpperCase().replaceAll("-", "_");
    const override = env[`VITE_COLOR_${mode === "light" ? "LIGHT_" : ""}${suffix}`]?.trim();
    if (override && /^#[\da-f]{6}$/i.test(override)) return override;
    if (!tokens.has(name)) throw new Error(`Missing ${mode} authorization color: ${name}`);
    return tokens.get(name);
  };
}

// Scope native message dialogs to Nabla's GTK process. The Polkit agent uses
// its own opt-in GTK theme, keeping all OS labels, icons and controls intact.
function dialogCss(root, color) {
  return `${root} {
  background-color: ${color("card")}; color: ${color("foreground")};
  font-family: "Adwaita Sans", "Noto Sans", sans-serif; font-size: 10.5pt;
}
${root} label { color: ${color("foreground")}; }
${root} .dim-label { color: ${color("muted-foreground")}; opacity: 1; }
${root} button {
  background-image: none; background-color: ${color("secondary")}; color: ${color("foreground")};
  border: 1px solid ${color("border")}; border-radius: 9px;
  padding: 6px 15px; min-height: 22px; box-shadow: none; text-shadow: none;
}
${root} button:hover { background-color: ${color("accent")}; }
${root} button:focus { outline: 2px solid ${color("primary")}; outline-offset: -3px; }
${root} button.default, ${root} button.suggested-action {
  background-color: ${color("primary")}; border-color: ${color("primary")};
  color: ${color("primary-foreground")}; font-weight: bold;
}
${root} button.default label, ${root} button.suggested-action label { color: ${color("primary-foreground")}; }
${root} button.default:hover, ${root} button.suggested-action:hover {
  background-color: mix(${color("primary")}, ${color("foreground")}, 0.1);
}
${root} button:disabled { opacity: 0.56; }
${root} separator { background-color: ${color("border")}; }`;
}

export function nativeAuthStyles(mode, env = process.env) {
  const c = palette(mode, env);
  const native = dialogCss("messagedialog", c);
  // GTK3 gives dialogs their own top-level CSS node, not a nested window.
  const surfaces = ["window", "dialog", "messagedialog"].map(root => `${dialogCss(root, c)}
${root}.background, ${root}.background:backdrop {
  background: ${c("card")}; color: ${c("foreground")};
}
${root} headerbar, ${root} .titlebar {
  color: ${c("foreground")}; background: ${c("card")}; box-shadow: none;
  border-bottom: 1px solid ${c("border")};
}
${root} entry {
  background: ${c("background")}; color: ${c("foreground")}; caret-color: ${c("foreground")};
  min-height: 30px; border: 1px solid ${c("border")}; border-radius: 9px;
  padding: 4px 10px; box-shadow: none;
}
${root} entry:focus { border-color: ${c("primary")}; box-shadow: 0 0 0 1px ${c("primary")}; }
${root} entry selection { background-color: ${c("primary")}; color: ${c("primary-foreground")}; }
${root} .dialog-action-area { padding: 8px; }
${root} .error, ${root} .error label { color: ${c("destructive")}; }
${root} expander title { color: ${c("muted-foreground")}; }`);
  const gtk = `@import url("resource:///org/gtk/libgtk/theme/Adwaita/gtk-contained${mode === "light" ? "" : "-dark"}.css");
${surfaces.join("\n")}`;
  // Xt's original LED indicator and keyboard grabs must not be changed. Do
  // not replace the authentication label that sudo passes to the OS helper.
  const askpass = `! Scoped to the system sudo askpass process; not the desktop X resource database.
*background: ${c("card")}
*foreground: ${c("foreground")}
*topShadowColor: ${c("border")}
*bottomShadowColor: ${c("border")}
*Dialog.title: sudo | X11 SSH Askpass
*Dialog.background: ${c("card")}
*Dialog.foreground: ${c("foreground")}
*Dialog.horizontalSpacing: 22
*Dialog.verticalSpacing: 16
*Dialog.shadowThickness: 0
*borderColor: ${c("border")}
*Button.background: ${c("secondary")}
*Button.foreground: ${c("foreground")}
*Button.shadowThickness: 0
*Button.horizontalSpacing: 16
*Button.verticalSpacing: 7
*okButton.background: ${c("primary")}
*okButton.foreground: ${c("primary-foreground")}
*Indicator.foreground: ${c("primary")}
*Indicator.background: ${c("accent")}
*Indicator.shadowThickness: 0
*Indicator.height: 8
*Indicator.width: 14
*Indicator.horizontalSpacing: 3
*Indicator.verticalSpacing: 8`;
  return { gtk, native, askpass };
}

export function packagedAuthStyles() {
  const lines = ['  install -dm755 "$pkgdir/usr/share/nabla/auth"'];
  for (const mode of ["dark", "light"]) {
    const { askpass, native } = nativeAuthStyles(mode);
    for (const [file, body] of [[`askpass-${mode}.ad`, askpass], [`dialog-${mode}.css`, native]]) {
      lines.push(`  printf '%s\\n' '${body}' > "$pkgdir/usr/share/nabla/auth/${file}"`);
    }
  }
  return lines.join("\n");
}
