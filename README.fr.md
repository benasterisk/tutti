# Tutti

*English version: [README.md](README.md)*

Répétition en ligne à faible latence. Prototype 0.1.

## Ce qu'il y a dans `dist/`

| Fichier | Pour |
|---|---|
| `tutti.exe` | Windows (WASAPI et ASIO). Il lui faut WebView2, présent d'office sur Windows 11. |
| `tutti.apk` | Android 8 et plus, téléphones 64 bits. S'installe en copiant le fichier sur le téléphone. |
| `tutti-cli.exe` | Ligne de commande : liste des périphériques, robot de mesure, console sans fenêtre. |

## Principe

- **Serveur relais** (`server/`) : un socket UDP, un fil, aucun décodage ni mixage. Un paquet audio repart vers les autres membres du salon dès qu'il est lu ; le serveur ne garde aucun tampon audio.
- **Audio** : 48 kHz mono, PCM 16 bits non compressé, paquets de 1,3 / 2,7 / 5,3 ms, chaque paquet répétant le précédent (un paquet perdu isolé ne s'entend pas). Environ 1,6 Mbit/s montant par entrée.
- **Moteur** (`core/`) : capture, envoi, réception, un tampon de réception adaptatif par musicien, mixage stéréo local. Le même sur PC et sur téléphone.
- **Interface** (`ui/web/`) : une page web servie sur `127.0.0.1` par l'application elle-même, identique partout. Elle dessine la console et envoie les gestes ; le son ne passe jamais par elle.
- **Priorité réseau** : les paquets audio sont marqués « voix » (DSCP). Utile sur la box et surtout en Wi-Fi ; la plupart des opérateurs ignorent ce marquage sur Internet.

## Fonctions

- Un module de rack par musicien : volume, panoramique, muet, solo, niveau, état du tampon. Habillage acier brun repris de JamRack (polices embarquées dans `ui/web/fonts.css`, licences dans `ui/fonts/`).
- Plusieurs entrées d'une même carte son, chacune envoyée comme un musicien à part (« Réglages audio »).
- **Piste d'accompagnement** : « Charger un morceau » accepte MP3, M4A/AAC, FLAC, WAV, AIFF, OGG Vorbis, ALAC. Le fichier est converti en 48 kHz mono avant lecture, puis joué en même temps chez soi et dans le salon. Les fichiers Opus ne sont pas lus.
- **Discussion** écrite par salon.
- **Invitation** : le bouton « Inviter » donne un message à envoyer ; le destinataire le colle sous « J'ai reçu une invitation », ou ouvre le lien `tutti://` si Tutti est installé.
- **Nom de salon** proposé au hasard (le dé), modifiable.
- **Vidéo** : bouton « Caméra ». De petites images (192 px, environ 8 par seconde) voyagent sur un port et des fils séparés de l'audio ; en cas de difficulté réseau ce sont elles qui sautent, jamais le son.
- « Jouer seul » : le serveur renvoie votre propre son, pour entendre le délai réel au casque.

## Organisation

| Dossier | Rôle |
|---|---|
| `proto/` | format des paquets |
| `server/` | relais audio, relais vidéo, page d'administration ; aucune dépendance |
| `core/` | moteur ; audio par cpal sur PC, par Oboe (AAudio faible latence) sur Android |
| `ui/` | serveur local de la page et API ; la page est dans `ui/web/` |
| `app/` | fenêtre de bureau et ligne de commande |
| `android/` | bibliothèque native, activité Java, script de construction de l'APK |

## Serveur (Unraid)

Dossier `/mnt/user/appdata/tutti`, conteneur `tutti`, réseau hôte.

- **UDP 4800** : audio et discussion.
- **UDP 4801** : vidéo.
- **TCP 4880** : administration, sur le réseau local seulement (`http://192.168.1.10:4880/`, utilisateur `admin`, mot de passe dans `.env`).

```
docker compose build && docker compose up -d
```

Pour jouer depuis l'extérieur, rediriger sur la box les ports UDP 4800 et 4801 vers l'Unraid. Ce n'est pas fait.

## Construire

```
cargo build --release -p tutti        # Windows, WASAPI seulement
build-asio.cmd                        # Windows avec ASIO -> target-asio\release
bash android/build.sh                 # Android -> dist/tutti.apk
```

- ASIO demande libclang (`pip install libclang`) et le SDK ASIO de Steinberg dans `D:\tools\asio_sdk`. En ASIO, l'entrée et la sortie doivent être la même carte.
- Android demande le JDK, le SDK et le NDK dans `D:\tools\android`. L'APK est signé avec une clé de test (`D:\tools\android\tutti-debug.keystore`) : la garder, sinon une mise à jour ne s'installera pas par-dessus l'ancienne version.

Travailler sur la page sans recompiler :

```
set TUTTI_UI_DIR=D:\Tutti\ui\web
tutti-cli ui
```

puis ouvrir l'adresse affichée. Ajouter `&demo` à l'adresse pour une console factice remplie de musiciens, `&demo=join` pour l'écran d'accueil, `&platform=android` pour la variante téléphone, `&fakecam` pour remplacer la caméra par une mire.

## Limites connues

- **Son jamais vérifié sur macOS ni sur Linux de bureau avec une vraie carte son** : les clients y sont compilés, lancés et testés avec des bots ; la VM macOS n'a aucun périphérique audio.
- **Apple Silicon** : le binaire universel contient la partie ARM, essayée sur un Mac M1 avec un relais local et des bots (Opus et PCM, aucune perte), pas encore avec une vraie carte son.
- **Caméra réelle non essayée** : la chaîne vidéo est vérifiée avec une mire de test.
- **ASIO jamais essayé avec une vraie interface** (construit contre le SDK, testé en WASAPI).
- Le nom et l'instrument des musiciens ne sont pas chiffrés, même en salon protégé.
- Le son passe toujours par le relais ; la liaison directe entre musiciens reste à faire.
- Pas de limite de débit par adresse sur le relais.
- Pas d'application iOS, pas de version navigateur.
- Les exécutables Windows ne sont pas signés et les applications macOS ne sont pas notarisées.
- Traductions (20 langues) faites par machine, non relues par des locuteurs.

## Langues

L'interface existe en 20 langues (les mêmes que le site de StemTube) : en, fr, es, de, pt-BR, it, nl, sv, pl, ru, uk, tr, ar, hi, zh, ja, ko, th, vi, id. La langue suit celle de l'appareil et se change sur l'écran d'entrée.

- Un fichier par langue dans `ui/i18n/<code>.json`, `fr.json` faisant référence.
- `python tools/i18n.py` contrôle les clés, les `{0}` et les balises, puis écrit `ui/web/lang.js` (embarqué dans l'exécutable et l'APK).
- Dans la page : `data-t="clé"` (texte), `data-th` (balises), `data-tp` (texte d'attente), `data-tt` (infobulle) ; dans le script : `t("clé", valeurs…)`.
- Le moteur répond en français ; `engineText` retrouve ses messages connus (clés `e_…`) et les affiche dans la langue choisie.
- Pas traduit : le journal de `tutti-cli`, la page d'administration du serveur, le message de secours d'Android si le moteur ne démarre pas.

## Qualité du son (0.4)

Réglage « Qualité du son » dans les réglages audio de l'écran d'accueil :

- **Opus automatique** (par défaut) : Opus en mode faible délai (2,5 ms d'anticipation), 112 kbit/s par voix en trames de 5 ms.
  Chaque client annonce au relais ce qu'il perd en réception ; quand un auditeur perd plus de 4 %, les émetteurs du salon
  descendent à 80 puis 56 kbit/s (trames de 10 ms au dernier cran), et remontent après une période calme.
- **Opus, qualité maximale** : le premier cran, sans adaptation.
- **Sans compression** : PCM comme avant (768 kbit/s par voix), pour la fibre ou le réseau local câblé.

Avec la redondance (chaque datagramme répète la trame précédente), un paquet perdu isolé ne s'entend pas ; au-delà, Opus
invente le son manquant au lieu de laisser un trou. Le relais ne décode rien : il doit seulement être en version 0.4.
`TUTTI_QOS=0` sur le relais désactive le marquage « voix » des paquets.

Essais : `tutti-cli bot --codec opus [--kbps N] [--drop P] [--report P]`.

## Vidéo (0.4)

Le bouton Caméra ouvre un panneau flottant avec toutes les caméras du salon ; un appui l'agrandit en plein écran. Sur PC, le
bouton ⧉ du panneau l'ouvre dans sa propre fenêtre (ou `tutti.exe --video`). La caméra se choisit dans la liste du panneau ;
le choix est mémorisé, et une caméra virtuelle (lien avec le téléphone de Windows) n'est plus prise par défaut.

## Android en arrière-plan (0.4)

Pendant une répétition, un service de premier plan (notification « Rehearsal in progress ») garde l'application, le processeur
et le Wi-Fi (mode faible latence) éveillés : sans lui Android gèle l'application dès qu'elle quitte l'écran.

## Salons protégés (0.5)

Interrupteur « Salon protégé » sur l'écran d'accueil. Celui qui crée le salon tire une clé au hasard (128 bits), gardée sur
son appareil ; elle ne passe jamais par le relais. On en dérive le nom du salon vu par le relais (`~` + 16 chiffres
hexadécimaux), la « porte » que le relais vérifie à l'entrée, et la clé qui chiffre le son, la discussion et la vidéo de bout
en bout (ChaCha20-Poly1305). Le relais ne voit que les noms des musiciens, leurs adresses et des paquets illisibles.

Deux invitations, au choix dans la fenêtre « Inviter » (avec le même lien en QR code) :

- **lien avec la clé** (`…&key=…`) : qui a le lien entre ;
- **« Je valide moi-même chaque entrée »** (`…&door=~…`, proposé au créateur) : le lien ne contient aucun secret. L'invité
  demande à entrer, le créateur voit son nom et un code à quatre chiffres (que l'invité peut lire à voix haute pour se faire
  reconnaître) et accepte ou refuse ; la clé part alors chiffrée pour ce seul appareil (échange X25519).

Limites : le nom des musiciens n'est pas chiffré ; un relais malveillant pourrait s'interposer dans une demande d'entrée
(pas dans un lien avec clé) ; les clients 0.4 n'entrent pas dans un salon protégé. Essais : `tutti-cli newkey`,
`tutti-cli bot --key CLÉ`, `tutti-cli knock --door ~PORTE`, `tutti-cli run --key CLÉ --owner --accept-all`.

## Relais sous Windows (0.5)

`tutti-relais.exe` (avec `tutti-server.exe` à côté) : une fenêtre qui démarre le relais et affiche l'adresse à donner, les
salons et les musiciens ; la fermer arrête le relais. `relais-pare-feu.cmd` autorise une fois pour toutes UDP 4800-4801.
La même page est joignable dans un navigateur de l'ordinateur (http://127.0.0.1:4880/, utilisateur `admin`, mot de passe
dans `relais-motdepasse.txt`).

Icônes : `python tools/icons.py` (Windows) ; `android/res/drawable/ic_fg.xml` (Android).

## macOS (0.5)

Client et relais se construisent sur un Mac avec les outils en ligne de commande d'Apple et rustup : `sh macos/build.sh`
produit `dist-mac/Tutti.app` et `dist-mac/Tutti Relais.app` en binaire universel (Intel et Apple Silicon, macOS 10.15
minimum), signés localement, et leurs archives `.zip`. `tutti-cli` est dans `Tutti.app/Contents/MacOS`.

Ces applications ne sont pas notarisées par Apple : au premier lancement, clic droit → Ouvrir (ou
`xattr -dr com.apple.quarantine Tutti.app`). Les réglages et le mot de passe du relais sont dans
`~/Library/Application Support/Tutti`.

## Accès depuis Internet (0.6)

Au démarrage, le relais demande à la box, par UPnP, de rediriger UDP 4800 et 4801 vers lui (pour une heure, renouvelée
tant qu'il tourne) et lit au passage l'adresse publique. Sa page (la fenêtre « Tutti · relais », ou /api/state) affiche :

- « Ports ouverts automatiquement », ou la raison de l'échec avec la marche à suivre pour ouvrir les ports à la main
  (valeurs exactes à saisir, vocabulaire des principales marques, en français ou en anglais selon le système) ;
- l'adresse à donner à distance et celle à donner sur place ;
- le cas où la box n'a pas d'adresse publique à elle (adresse partagée par l'opérateur, second routeur) : ouvrir des
  ports n'y changera rien.

Sans réponse de la box, l'adresse publique est demandée en HTTP à api.ipify.org puis checkip.amazonaws.com.
Réglages : `TUTTI_UPNP=0`, `TUTTI_PUBLIC_LOOKUP=0`, `TUTTI_PUBLIC_ADDR=nom.exemple.org` (adresse imposée).
« La box a accepté » ne prouve pas qu'un musicien extérieur entre : seul un essai depuis l'extérieur le prouve.

Le relais donne ces adresses aux clients (message INFO). Les invitations écrites depuis Tutti contiennent alors
l'adresse publique, et l'adresse locale en secours (`…&lan=…`) : celui qui est dans la même maison et dont la box ne
sait pas « ressortir et rentrer » bascule tout seul sur l'adresse locale au bout de quatre secondes.

## Linux de bureau (0.6)

Un seul paquet, `tutti_VERSION_amd64.deb` (Ubuntu 22.04 et plus récent, Debian 12 et plus récent), installe le client
(`tutti`), le relais à fenêtre (`tutti-relais`, `tutti-server`) et l'outil en ligne de commande (`tutti-cli`), avec
leurs entrées de menu et l'ouverture des liens `tutti://` : `sudo apt install ./tutti_0.6.0_amd64.deb`. L'archive
`tutti-VERSION-linux-x86_64.tar.gz` contient les mêmes programmes pour les autres distributions (il faut alors
WebKitGTK 4.1, GTK 3, ALSA et libxdo).

Son : ALSA (et donc PipeWire ou PulseAudio par leur couche ALSA), ou JACK si un serveur JACK tourne.

Construction : `sh linux/docker-build.sh` sur une machine avec Docker (environnement Ubuntu 22.04 décrit par
`linux/Dockerfile`), ou `sh linux/build.sh` directement sur un Linux qui a les paquets de développement cités en tête
du script. Les fenêtres s'attachent au conteneur GTK, ce qui est nécessaire sous Wayland.

## Annuaire public (0.7)

Un relais et un salon sont privés tant que personne n'en décide autrement.

- **Relais public** : dans la fenêtre du relais, « Annuaire public » l'inscrit dans la liste que voient
  toutes les applications, avec un nom et une présentation. Sous Docker : `TUTTI_PUBLIC=1`,
  `TUTTI_NAME`, `TUTTI_ABOUT`, ou la page d'administration (réglage gardé dans `TUTTI_SETTINGS`).
  Un relais privé n'apparaît nulle part et aucun de ses salons ne peut être public.
- **Salon public** : sur un relais public, le maître du salon (le plus ancien présent) le déclare public
  avec un commentaire (style, qui peut entrer), par le bouton « Salon privé » de la console.
  Un salon protégé reste toujours privé.
- **Côté musicien** : « Salons publics » sur l'écran d'entrée liste les relais et leurs salons ; on entre d'un clic.

L'annuaire est le même programme que le relais dans un autre rôle (`TUTTI_DIRECTORY_LISTEN=0.0.0.0:4890`,
`server/src/directory.rs`). Un relais public s'y annonce chaque minute en HTTP simple
(`POST /announce` : nom, présentation, port, nombre de musiciens, salons publics) ; l'annuaire le liste
sous l'adresse d'où vient l'annonce, et seulement après l'avoir joint par un datagramme `PROBE`.
Il ne garde rien sur disque et oublie un relais muet depuis 150 s. Les applications lisent `GET /list`.
Adresse par défaut : `tutti.openmindlab.fr:80/annuaire` ; `TUTTI_DIRECTORY=hôte:port/chemin` en désigne
un autre (relais et application), `TUTTI_DIRECTORY_LAN=1` fait un annuaire pour un seul réseau.
Messages ajoutés au protocole : `PROBE`/`PROBED`, `ROOMINFO`, `ROOMSTATE` (voir `proto/src/lib.rs`).

Limites : pas de modération des noms et commentaires autre qu'une liste d'adresses refusées
(`TUTTI_DIRECTORY_BLOCK`) ; les annonces passent en clair ; un salon public n'est pas chiffré.

La fenêtre du relais est en 20 langues : dictionnaires `server/i18n/<code>.json`, puis
`python tools/relay_i18n.py`.

## Mises à jour et salons permanents (0.8)

- **Mises à jour.** Chaque version publie `tutti-update.txt`, un manifeste avec le numéro de version et l'empreinte SHA-256 de chaque fichier, signé par une clé Ed25519 dont la partie privée reste sur l'ordinateur de celui qui publie (`update/src/lib.rs` contient la partie publique). Les clients et les relais le lisent dans la dernière version de GitHub au démarrage puis toutes les six heures. Un manifeste qui n'est pas signé par cette clé, ou un fichier dont l'empreinte diffère, n'est pas installé.
- **Client.** L'écran d'entrée affiche « Version X disponible ». Sous Windows, macOS et avec le tar.gz Linux, un clic télécharge la nouvelle version, la met en place et relance le programme. Installé par le .deb, le clic ouvre la page de téléchargement ; sur Android il ouvre l'APK dans le navigateur et Android demande avant d'installer.
- **Relais.** La page du relais a un module « Mises à jour ». Par défaut le relais se met à jour tout seul quand il est vide (interrupteur dans la page, `autoupdate=0` dans le fichier de réglages) ; avec des musiciens présents il attend, ou le gardien clique et confirme. Dans Docker le relais ne se remplace pas lui-même : sa page signale la nouvelle version et le gardien reconstruit (`git pull && docker compose up -d --build`). Un workflow (`.github/workflows/relay-image.yml`) pourra publier une image toute faite sur le registre de GitHub quand Actions sera activé sur le compte.
- **Désactiver.** `TUTTI_UPDATE=off` empêche le programme de chercher des versions.
- **Publier.** `python tools/release.py` écrit le manifeste signé et `SHA256SUMS.txt` à partir des fichiers de `dist/`.
- **Salons permanents.** Dans le fichier de réglages du relais, des lignes `room=nom | commentaire` déclarent des salons que l'annuaire public liste même vides ; aucun musicien ne peut les modifier.
