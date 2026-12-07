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
- Choix d’une version stable depuis le catalogue officiel de Minecraft
- Installation des fichiers vanilla depuis les métadonnées officielles
- Connexion Microsoft sécurisée avec PKCE et vérification du profil Minecraft Java
- Écrans de départ pour les mods et les serveurs
- Lancement du jeu, Java automatique, mods et serveurs à venir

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
Java n’est pas encore installé automatiquement et le jeu ne peut pas encore
être lancé depuis l’application.
