# Nekhia Launcher

Launcher Minecraft Java multiplateforme, avec Windows comme première cible.
L’application est construite avec Tauri 2, React et TypeScript.

## Développement

Prérequis :

- Node.js et npm
- Rust avec Cargo
- Les dépendances système Tauri adaptées à ton système :
  - [Windows](https://tauri.app/start/prerequisites/#windows)
  - [Linux](https://tauri.app/start/prerequisites/#linux)

Installe Rust depuis [rust-lang.org](https://www.rust-lang.org/tools/install), puis
installe les dépendances JavaScript et démarre l’application :

```powershell
npm install
npm run tauri dev
```

Pour vérifier la partie interface sans compiler l’application native :

```powershell
npm run build
```

## État du projet

- Squelette de l’application et navigation de base
- Création et sélection de profils, enregistrées localement
- Suppression d’un profil avec possibilité de conserver ou de supprimer
  définitivement ses mondes, mods et réglages ; les fichiers Minecraft partagés
  restent en place. Un dossier conservé n’apparaît plus dans la liste des profils.
- Serveurs enregistrés localement (nom + adresse) et bouton « Rejoindre » qui
  lance le profil sélectionné directement sur le serveur
- Choix d’une version stable depuis le catalogue officiel de Minecraft
- Installation des fichiers vanilla depuis les métadonnées officielles
- Installation automatique du runtime Java requis depuis les fichiers Mojang,
  avec vérification des tailles et empreintes SHA-1
- Connexion Microsoft sécurisée avec PKCE et vérification du profil Minecraft Java
- Lancement d’un profil vanilla avec un dossier de jeu isolé par profil
- Barre de progression de l’installation avec pourcentage
- Mode test hors ligne (pseudo local) en attendant l’approbation Microsoft de l’API Minecraft
- Loaders Fabric, Quilt, Forge et NeoForge par profil (les installeurs Forge et
  NeoForge utilisent le runtime Java de Mojang)
- Mods Modrinth : recherche, installation avec dépendances (taille et SHA-1
  vérifiées), liste et suppression ; bouton d’ouverture du dossier du profil
- Pack PvP prédéfini : crée un profil Fabric séparé avec Toggle Sprint et Armor
  HUD (et leurs dépendances Modrinth), installés avec le profil
- Serveurs à venir

Dans « Mods & packs », crée un profil PvP, choisis une version Minecraft
compatible avec les deux mods, puis installe le profil. Toggle Sprint s'active
avec une touche configurable en jeu. Si l'installation du pack échoue, elle
peut être relancée ; avant de changer de version, supprime les mods partiellement
installés dans le dossier du profil. Après installation, les mods ne sont pas
automatiquement remplacés si la version ou le loader du profil change.

L’installation vanilla récupère le client, les bibliothèques, les ressources et
les fichiers natifs dans le dossier de données de l’application. La connexion
Microsoft ouvre le navigateur système et utilise OAuth avec PKCE ; aucun mot de
passe n’est saisi dans le launcher et aucun secret client n’est utilisé. Les
jetons restent en mémoire pendant la session et ne sont pas conservés après la
fermeture de l’application.

Minecraft demande l’approbation des nouvelles applications qui accèdent à ses
API Java. Le test complet de la connexion Minecraft peut donc nécessiter
l’autorisation de l’application Nekhia Launcher via le
[processus officiel de revue des API Java](https://help.minecraft.net/hc/en-us/articles/16254801392141-Java-Edition-Game-Service-API-Review-or-Application-Process).
Le lancement du jeu nécessite une session Microsoft active et une version
compatible de Java. Le runtime géré par Mojang est téléchargé dans le dossier
de données du launcher, sans installation système, à partir des fichiers bruts
déclarés dans les métadonnées Mojang. Les fichiers sont vérifiés par taille et
empreinte SHA-1. Pour les versions sans métadonnées de runtime, Java doit être
accessible via `JAVA_HOME` ou `PATH`.
Le lancement avec un compte réel ne pourra être testé qu’après l’approbation
des API Java par Minecraft.
