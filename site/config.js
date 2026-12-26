// LE SEUL FICHIER À MODIFIER À CHAQUE VERSION.
// Adresse d'un fichier : {repo}/releases/download/{tag}/{nom du fichier}
window.TUTTI_SITE = {

  // >>> VALEUR PROVISOIRE, À REMPLACER par l'adresse du dépôt, par exemple
  // >>> "https://github.com/compte/depot" (sans barre oblique à la fin).
  // Tant qu'elle contient ".invalid", la page de téléchargement affiche un avertissement.
  repo: "https://github.com/benasterisk/tutti",

  version: "0.7.0",
  tag: "v{version}",

  // Noms des fichiers joints à la release. {version} devient 0.6.0, {short} devient 0.6.
  // ready: false affiche « Bientôt » au lieu du bouton ; passer à true une fois le fichier publié.
  files: {
    windows:      { name: "tutti.exe",                            ready: true },
    macos:        { name: "Tutti-{version}-mac.zip",              ready: true },
    android:      { name: "Tutti-{short}.apk",                    ready: true },
    linux:        { name: "tutti_{version}_amd64.deb",            ready: true },
    linuxTar:     { name: "tutti-{version}-linux-x86_64.tar.gz",  ready: true },
    relayWindows: { name: "Tutti-Relais-{version}-windows.zip",   ready: true },
    relayMacos:   { name: "Tutti-Relais-{version}-mac.zip",       ready: true },
    relayLinux:   { name: "tutti_{version}_amd64.deb",            ready: true },   // le même paquet contient le client et le relais
    // Sources pour Docker : archive fabriquée par GitHub à partir du tag.
    source:       { url: "{repo}/archive/refs/tags/{tag}.zip", name: "{tag}.zip", ready: true }
  }
};
