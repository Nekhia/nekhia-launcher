import { useEffect, useState, type FormEvent } from "react";
import { listen } from "@tauri-apps/api/event";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import "./App.css";

type View = "home" | "profiles" | "mods" | "servers";

type Loader = "vanilla" | "fabric" | "quilt" | "forge" | "neoforge";

const LOADERS: { id: Loader; label: string }[] = [
  { id: "vanilla", label: "Vanilla" },
  { id: "fabric", label: "Fabric" },
  { id: "quilt", label: "Quilt" },
  { id: "forge", label: "Forge" },
  { id: "neoforge", label: "NeoForge" },
];

type Profile = {
  id: string;
  name: string;
  createdAt: string;
  versionId?: string;
  loader?: Loader;
  installedVersionId?: string;
  installedLoader?: Loader;
  launchVersionId?: string;
  pendingPack?: "pvp";
};

const PVP_MODS = [
  { projectId: "N8Pmw3EX", name: "Toggle Sprint" },
  { projectId: "AghHBZC5", name: "Armor HUD" },
];

function isProfileInstalled(profile: Profile, versionId: string): boolean {
  return (
    Boolean(versionId) &&
    !profile.pendingPack &&
    profile.installedVersionId === versionId &&
    (profile.installedLoader ?? "vanilla") === (profile.loader ?? "vanilla")
  );
}

type InstallProgressUpdate = {
  profileId: string;
  versionId: string;
  stage: string;
  taskLabel: string | null;
  received: number | null;
  total: number | null;
  percent?: number | null;
  completed?: number;
};

type ModHit = {
  projectId: string;
  title: string;
  description: string;
  iconUrl: string | null;
  downloads: number;
  author: string;
};

type InstalledMod = {
  fileName: string;
  size: number;
};

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

type InstallProfileResult = {
  profileId: string;
  versionId: string;
  launchVersionId: string;
};

type MinecraftAccount = {
  id: string;
  name: string;
};

type MinecraftProcessStarted = {
  profileId: string;
  versionId: string;
};

type MicrosoftLoginStart = {
  authorizationUrl: string;
};

type MinecraftVersion = {
  id: string;
  type: string;
};

type MinecraftVersionManifest = {
  latest: {
    release: string;
    snapshot: string;
  };
  versions: MinecraftVersion[];
};

const PROFILES_KEY = "nekhia-launcher.profiles";
const SELECTED_PROFILE_KEY = "nekhia-launcher.selected-profile";
const SERVERS_KEY = "nekhia-launcher.servers";

type Server = { id: string; name: string; address: string };

function isServerArray(value: unknown): value is Server[] {
  return (
    Array.isArray(value) &&
    value.every(
      (item: unknown) =>
        typeof item === "object" &&
        item !== null &&
        "id" in item &&
        typeof item.id === "string" &&
        "name" in item &&
        typeof item.name === "string" &&
        "address" in item &&
        typeof item.address === "string",
    )
  );
}

function isValidServerAddress(address: string): boolean {
  const match = /^([A-Za-z0-9][A-Za-z0-9.-]*)(?::(\d{1,5}))?$/.exec(address);
  return match !== null && (match[2] === undefined || (Number(match[2]) > 0 && Number(match[2]) < 65536));
}
const VERSION_MANIFEST_URL =
  "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";

const navigation: { id: View; label: string; icon: string }[] = [
  { id: "home", label: "Accueil", icon: "⌂" },
  { id: "profiles", label: "Profils", icon: "▣" },
  { id: "mods", label: "Mods & packs", icon: "✳" },
  { id: "servers", label: "Serveurs", icon: "◉" },
];

function isProfileArray(value: unknown): value is Profile[] {
  return (
    Array.isArray(value) &&
    value.every(
      (item: unknown) =>
        typeof item === "object" &&
        item !== null &&
        "id" in item &&
        typeof item.id === "string" &&
        "name" in item &&
        typeof item.name === "string" &&
        "createdAt" in item &&
        typeof item.createdAt === "string" &&
        Number.isFinite(Date.parse(item.createdAt)) &&
        (!("versionId" in item) || typeof item.versionId === "string") &&
        (!("installedVersionId" in item) ||
          typeof item.installedVersionId === "string") &&
        (!("loader" in item) ||
          LOADERS.some((loader) => loader.id === item.loader)) &&
        (!("installedLoader" in item) ||
          LOADERS.some((loader) => loader.id === item.installedLoader)) &&
        (!("launchVersionId" in item) ||
          typeof item.launchVersionId === "string") &&
        (!("pendingPack" in item) || item.pendingPack === "pvp"),
    )
  );
}

function getInstallProgressLabel(progress: InstallProgressUpdate): string {
  switch (progress.stage) {
    case "ResolveVersion":
      return "Récupération des métadonnées officielles…";
    case "DownloadLibraries":
      return "Téléchargement des bibliothèques…";
    case "DownloadAssets":
      return "Téléchargement des ressources…";
    case "ExtractNatives":
      return "Préparation des fichiers du jeu…";
    case "InstallRuntime":
      return "Préparation de Java…";
    case "InstallPack":
      return `Installation du pack PvP : ${progress.taskLabel ?? "mods"}…`;
    case "TaskStarted":
      return `Téléchargement : ${progress.taskLabel ?? "fichier"}`;
    case "BytesReceived":
      return `Téléchargement : ${progress.taskLabel ?? "fichier"}`;
    case "TaskSkipped":
      return `Déjà à jour : ${progress.taskLabel ?? "fichier"}`;
    case "TaskFinished":
      return `Terminé : ${progress.taskLabel ?? "fichier"}`;
    default:
      return "Installation des fichiers de Minecraft…";
  }
}

function isMinecraftVersionManifest(
  value: unknown,
): value is MinecraftVersionManifest {
  return (
    typeof value === "object" &&
    value !== null &&
    "latest" in value &&
    typeof value.latest === "object" &&
    value.latest !== null &&
    "release" in value.latest &&
    typeof value.latest.release === "string" &&
    "snapshot" in value.latest &&
    typeof value.latest.snapshot === "string" &&
    "versions" in value &&
    Array.isArray(value.versions) &&
    value.versions.every(
      (version: unknown) =>
        typeof version === "object" &&
        version !== null &&
        "id" in version &&
        typeof version.id === "string" &&
        "type" in version &&
        typeof version.type === "string",
    )
  );
}

function App() {
  const isDesktopApp = isTauri();
  const [activeView, setActiveView] = useState<View>("home");
  const [profiles, setProfiles] = useState<Profile[]>([]);
  const [minecraftVersions, setMinecraftVersions] = useState<
    MinecraftVersion[]
  >([]);
  const [latestRelease, setLatestRelease] = useState<string | null>(null);
  const [selectedProfileId, setSelectedProfileId] = useState<string | null>(
    null,
  );
  const [isStorageLoaded, setIsStorageLoaded] = useState(false);
  const [isProfileDialogOpen, setIsProfileDialogOpen] = useState(false);
  const [profileToDelete, setProfileToDelete] = useState<Profile | null>(null);
  const [isDeletingProfile, setIsDeletingProfile] = useState(false);
  const [deleteProfileError, setDeleteProfileError] = useState<string | null>(null);
  const [profileName, setProfileName] = useState("");
  const [storageError, setStorageError] = useState<string | null>(null);
  const [versionError, setVersionError] = useState<string | null>(null);
  const [isLoadingVersions, setIsLoadingVersions] = useState(true);
  const [activeInstallProfileId, setActiveInstallProfileId] = useState<
    string | null
  >(null);
  const [activeInstallProgress, setActiveInstallProgress] =
    useState<InstallProgressUpdate | null>(null);
  const [installError, setInstallError] = useState<string | null>(null);
  const [activeLaunchProfileId, setActiveLaunchProfileId] = useState<
    string | null
  >(null);
  const [isMinecraftRunning, setIsMinecraftRunning] = useState(false);
  const [launchError, setLaunchError] = useState<string | null>(null);
  const [minecraftAccount, setMinecraftAccount] =
    useState<MinecraftAccount | null>(null);
  const [isAuthenticating, setIsAuthenticating] = useState(false);
  const [authError, setAuthError] = useState<string | null>(null);
  const [offlineUsername, setOfflineUsername] = useState<string | null>(null);
  const [modsQuery, setModsQuery] = useState("");
  const [modResults, setModResults] = useState<ModHit[]>([]);
  const [installedMods, setInstalledMods] = useState<InstalledMod[]>([]);
  const [isSearchingMods, setIsSearchingMods] = useState(false);
  const [installingModId, setInstallingModId] = useState<string | null>(null);
  const [isRemovingMod, setIsRemovingMod] = useState(false);
  const [modsLoads, setModsLoads] = useState(0);
  const [modsError, setModsError] = useState<string | null>(null);
  const [modsMessage, setModsMessage] = useState<string | null>(null);
  const [offlineDraft, setOfflineDraft] = useState("");
  const [servers, setServers] = useState<Server[]>([]);
  const [serverName, setServerName] = useState("");
  const [serverAddress, setServerAddress] = useState("");
  const [serversError, setServersError] = useState<string | null>(null);
  const [serverToDelete, setServerToDelete] = useState<Server | null>(null);
  const canLaunch = Boolean(minecraftAccount) || offlineUsername !== null;

  function enableOfflineMode() {
    const username = offlineDraft.trim();
    if (!/^\w{3,16}$/.test(username)) {
      setAuthError(
        "Le pseudo hors ligne doit faire 3 à 16 caractères (lettres, chiffres ou _).",
      );
      return;
    }
    setAuthError(null);
    setOfflineUsername(username);
  }
  async function signInWithMicrosoft() {
    if (!isDesktopApp || isAuthenticating) return;

    setIsAuthenticating(true);
    setAuthError(null);
    try {
      const login = await invoke<MicrosoftLoginStart>("begin_microsoft_login");
      await openUrl(login.authorizationUrl);
      const account = await invoke<MinecraftAccount>(
        "complete_microsoft_login",
      );
      setMinecraftAccount(account);
    } catch (error) {
      try {
        await invoke("cancel_microsoft_login");
      } catch (cleanupError) {
        console.error("Impossible d’annuler la connexion Microsoft :", cleanupError);
      }
      setMinecraftAccount(null);
      setAuthError(
        `Connexion impossible : ${error instanceof Error ? error.message : String(error)}`,
      );
    } finally {
      setIsAuthenticating(false);
    }
  }

  async function signOutOfMinecraft() {
    try {
      await invoke("logout_minecraft");
      setMinecraftAccount(null);
      setAuthError(null);
    } catch (error) {
      setAuthError(
        `Déconnexion impossible : ${error instanceof Error ? error.message : String(error)}`,
      );
    }
  }

  useEffect(() => {
    const controller = new AbortController();

    async function loadMinecraftVersions() {
      try {
        const response = await fetch(VERSION_MANIFEST_URL, {
          signal: controller.signal,
        });
        if (!response.ok) {
          throw new Error(`Version manifest request failed: ${response.status}`);
        }

        const manifest: unknown = await response.json();
        if (!isMinecraftVersionManifest(manifest)) {
          throw new Error("Version manifest has an unexpected format.");
        }

        setMinecraftVersions(
          manifest.versions.filter((version) => version.type === "release"),
        );
        setLatestRelease(manifest.latest.release);
        setVersionError(null);
      } catch (error) {
        if (error instanceof DOMException && error.name === "AbortError") {
          return;
        }
        setVersionError(
          "Impossible de charger les versions officielles. Vérifie ta connexion puis réessaie.",
        );
      } finally {
        if (!controller.signal.aborted) {
          setIsLoadingVersions(false);
        }
      }
    }

    void loadMinecraftVersions();
    return () => controller.abort();
  }, []);

  useEffect(() => {
    try {
      const savedProfiles = window.localStorage.getItem(PROFILES_KEY);
      const savedSelection = window.localStorage.getItem(SELECTED_PROFILE_KEY);

      if (savedProfiles !== null) {
        const parsedProfiles: unknown = JSON.parse(savedProfiles);
        if (!isProfileArray(parsedProfiles)) {
          throw new Error("Stored profile data is invalid.");
        }

        setProfiles(parsedProfiles);
        if (
          savedSelection &&
          parsedProfiles.some((profile) => profile.id === savedSelection)
        ) {
          setSelectedProfileId(savedSelection);
        }
      }
    } catch {
      setStorageError(
        "Les profils enregistrés n’ont pas pu être lus. Tu peux en créer un nouveau.",
      );
    } finally {
      setIsStorageLoaded(true);
    }
  }, []);

  const selectedProfile =
    profiles.find((profile) => profile.id === selectedProfileId) ?? null;

  useEffect(() => {
    try {
      const savedServers = window.localStorage.getItem(SERVERS_KEY);
      if (savedServers !== null) {
        const parsed: unknown = JSON.parse(savedServers);
        if (!isServerArray(parsed)) throw new Error("Invalid server data.");
        setServers(parsed);
      }
    } catch {
      setServersError("Les serveurs enregistrés n’ont pas pu être lus.");
    }
  }, []);

  function persistServers(nextServers: Server[]) {
    setServers(nextServers);
    try {
      window.localStorage.setItem(SERVERS_KEY, JSON.stringify(nextServers));
    } catch {
      setServersError("Les serveurs n’ont pas pu être enregistrés sur cet appareil.");
    }
  }

  function addServer(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const name = serverName.trim();
    const address = serverAddress.trim();
    if (!name) return;
    if (!isValidServerAddress(address)) {
      setServersError("Adresse invalide (ex. play.exemple.fr ou play.exemple.fr:25566).");
      return;
    }
    setServersError(null);
    persistServers([...servers, { id: crypto.randomUUID(), name, address }]);
    setServerName("");
    setServerAddress("");
  }

  function createProfile(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const name = profileName.trim();
    if (!name) return;

    const profile: Profile = {
      id: crypto.randomUUID(),
      name,
      createdAt: new Date().toISOString(),
      versionId: latestRelease ?? "",
    };
    const nextProfiles = [...profiles, profile];

    setProfiles(nextProfiles);
    setSelectedProfileId(profile.id);
    setActiveView("profiles");
    setProfileName("");
    setIsProfileDialogOpen(false);

    try {
      window.localStorage.setItem(PROFILES_KEY, JSON.stringify(nextProfiles));
      window.localStorage.setItem(SELECTED_PROFILE_KEY, profile.id);
      setStorageError(null);
    } catch {
      setStorageError(
        "Le profil a été créé, mais sa sauvegarde ou sa sélection n’a pas pu être enregistrée sur cet appareil.",
      );
    }
  }

  function createPvpProfile() {
    if (!isStorageLoaded || !isDesktopApp || activeInstallProfileId !== null) return;
    const profile: Profile = {
      id: crypto.randomUUID(),
      name: "Pack PvP",
      createdAt: new Date().toISOString(),
      versionId: latestRelease ?? "",
      loader: "fabric",
      pendingPack: "pvp",
    };
    const nextProfiles = [...profiles, profile];
    try {
      window.localStorage.setItem(PROFILES_KEY, JSON.stringify(nextProfiles));
      window.localStorage.setItem(SELECTED_PROFILE_KEY, profile.id);
      setStorageError(null);
    } catch {
      setStorageError(
        "Le profil a été créé, mais sa sauvegarde ou sa sélection n’a pas pu être enregistrée sur cet appareil.",
      );
    }
    setProfiles(nextProfiles);
    setSelectedProfileId(profile.id);
    setActiveView("profiles");
  }

  function updateProfileVersion(profileId: string, versionId: string) {
    const nextProfiles = profiles.map((profile) =>
      profile.id === profileId
        ? {
            ...profile,
            versionId,
            installedVersionId:
              profile.installedVersionId === versionId
                ? profile.installedVersionId
                : undefined,
          }
        : profile,
    );
    setProfiles(nextProfiles);

    try {
      window.localStorage.setItem(PROFILES_KEY, JSON.stringify(nextProfiles));
      setStorageError(null);
    } catch {
      setStorageError(
        "La version a été choisie pour cette session, mais n’a pas pu être enregistrée sur cet appareil.",
      );
    }
  }

  function updateProfileLoader(profileId: string, loader: Loader) {
    const nextProfiles = profiles.map((profile) =>
      profile.id === profileId ? { ...profile, loader } : profile,
    );
    setProfiles(nextProfiles);

    try {
      window.localStorage.setItem(PROFILES_KEY, JSON.stringify(nextProfiles));
      setStorageError(null);
    } catch {
      setStorageError(
        "Le loader a été choisi pour cette session, mais n’a pas pu être enregistré sur cet appareil.",
      );
    }
  }

  async function installProfile(profile: Profile) {
    const versionId = profile.versionId || latestRelease;
    if (!versionId) {
      setInstallError(
        "Choisis une version Minecraft disponible avant de lancer l’installation.",
      );
      return;
    }

    setInstallError(null);
    setActiveInstallProfileId(profile.id);
    setActiveInstallProgress({
      profileId: profile.id,
      versionId,
      stage: "ResolveVersion",
      taskLabel: null,
      received: null,
      total: null,
    });

    let unlisten: (() => void) | undefined;
    try {
      unlisten = await listen<InstallProgressUpdate>(
        "minecraft-install-progress",
        ({ payload }) => {
          if (
            payload.profileId === profile.id &&
            payload.versionId === versionId
          ) {
            trackInstallProgress(payload);
          }
        },
      );

      const loader = profile.loader ?? "vanilla";
      if (profile.pendingPack && loader !== "fabric") {
        throw new Error("Le pack PvP nécessite le loader Fabric.");
      }
      const result = await invoke<InstallProfileResult>(
        "install_minecraft_profile",
        { profileId: profile.id, versionId, loader },
      );
      if (result.profileId !== profile.id || result.versionId !== versionId) {
        throw new Error(
          "La réponse du programme d’installation ne correspond pas au profil demandé.",
        );
      }

      if (profile.pendingPack === "pvp") {
        for (const mod of PVP_MODS) {
          setActiveInstallProgress({
            profileId: profile.id,
            versionId,
            stage: "InstallPack",
            taskLabel: mod.name,
            received: null,
            total: null,
          });
          await invoke<string[]>("install_modrinth_mod", {
            profileId: profile.id,
            projectId: mod.projectId,
            minecraftVersion: versionId,
            loader: "fabric",
          });
        }
      }

      const nextProfiles = profiles.map((currentProfile) =>
        currentProfile.id === profile.id
          ? {
              ...currentProfile,
              installedVersionId: versionId,
              installedLoader: loader,
              launchVersionId: result.launchVersionId,
              ...(currentProfile.pendingPack ? { pendingPack: undefined } : {}),
            }
          : currentProfile,
      );
      setProfiles(nextProfiles);
      try {
        window.localStorage.setItem(PROFILES_KEY, JSON.stringify(nextProfiles));
        setStorageError(null);
      } catch {
        setStorageError(
          "Minecraft est installé, mais l’état du profil n’a pas pu être enregistré sur cet appareil.",
        );
      }
    } catch (error) {
      setActiveInstallProgress(null);
      setInstallError(
        `L’installation a échoué : ${error instanceof Error ? error.message : String(error)}${profile.pendingPack ? " Certains mods ont peut-être déjà été téléchargés. Réessaie avec la même version ; avant d’en changer, supprime les mods partiellement installés dans le dossier du profil." : ""}`,
      );
    } finally {
      unlisten?.();
      setActiveInstallProfileId(null);
    }
  }

  function trackInstallProgress(payload: InstallProgressUpdate) {
    const isFileDone =
      payload.stage === "TaskFinished" || payload.stage === "TaskSkipped";
    setActiveInstallProgress((previous) => {
      const sameInstall =
        previous?.profileId === payload.profileId &&
        previous?.versionId === payload.versionId;
      const previousPercent = sameInstall ? (previous?.percent ?? null) : null;
      const percent =
        payload.percent == null
          ? previousPercent
          : Math.max(payload.percent, previousPercent ?? 0);
      return {
        ...payload,
        percent,
        completed: (previous?.completed ?? 0) + (isFileDone ? 1 : 0),
      };
    });
  }

  async function openProfileFolder(profile: Profile) {
    try {
      await invoke("open_profile_folder", { profileId: profile.id });
    } catch (error) {
      setLaunchError(
        `Impossible d’ouvrir le dossier : ${error instanceof Error ? error.message : String(error)}`,
      );
    }
  }

  const modsProfileId = selectedProfile?.id ?? null;
  const modsVersionId = selectedProfile
    ? selectedProfile.versionId || latestRelease || ""
    : "";
  const modsLoader = selectedProfile?.loader ?? "vanilla";
  const canManageMods =
    isDesktopApp && modsLoader !== "vanilla" && Boolean(modsVersionId);

  async function refreshInstalledMods(profileId: string) {
    setModsLoads((count) => count + 1);
    try {
      setInstalledMods(
        await invoke<InstalledMod[]>("list_profile_mods", { profileId }),
      );
    } catch (error) {
      setModsError(errorMessage(error));
    } finally {
      setModsLoads((count) => count - 1);
    }
  }

  useEffect(() => {
    if (activeView !== "mods" || !modsProfileId || !isDesktopApp) return;
    void refreshInstalledMods(modsProfileId);
  }, [activeView, modsProfileId, isDesktopApp]);

  async function searchMods(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!canManageMods) return;

    setIsSearchingMods(true);
    setModsError(null);
    setModsMessage(null);
    try {
      setModResults(
        await invoke<ModHit[]>("search_modrinth_mods", {
          query: modsQuery,
          minecraftVersion: modsVersionId,
          loader: modsLoader,
        }),
      );
    } catch (error) {
      setModsError(errorMessage(error));
    } finally {
      setIsSearchingMods(false);
    }
  }

  async function installMod(hit: ModHit) {
    if (!modsProfileId || !canManageMods || installingModId) return;

    setInstallingModId(hit.projectId);
    setModsError(null);
    setModsMessage(null);
    try {
      const files = await invoke<string[]>("install_modrinth_mod", {
        profileId: modsProfileId,
        projectId: hit.projectId,
        minecraftVersion: modsVersionId,
        loader: modsLoader,
      });
      setModsMessage(`Installé : ${files.join(", ")}`);
      await refreshInstalledMods(modsProfileId);
    } catch (error) {
      setModsError(errorMessage(error));
    } finally {
      setInstallingModId(null);
    }
  }

  async function removeMod(fileName: string) {
    if (!modsProfileId || isRemovingMod) return;
    setIsRemovingMod(true);
    try {
      await invoke("remove_profile_mod", {
        profileId: modsProfileId,
        fileName,
      });
      setModsMessage(`Supprimé : ${fileName}`);
      await refreshInstalledMods(modsProfileId);
    } catch (error) {
      setModsError(errorMessage(error));
    } finally {
      setIsRemovingMod(false);
    }
  }

  async function launchProfile(profile: Profile, server?: string) {
    const versionId = profile.versionId || latestRelease;
    if (!isDesktopApp || !canLaunch || activeLaunchProfileId !== null) {
      return;
    }
    if (!versionId || !isProfileInstalled(profile, versionId)) {
      setLaunchError("Installe d’abord la version choisie pour ce profil.");
      return;
    }
    const launchId = profile.launchVersionId ?? versionId;

    setLaunchError(null);
    setActiveInstallProgress(null);
    setIsMinecraftRunning(false);
    setActiveLaunchProfileId(profile.id);
    let unlistenProgress: (() => void) | undefined;
    let unlistenProcessStarted: (() => void) | undefined;
    try {
      unlistenProgress = await listen<InstallProgressUpdate>(
        "minecraft-install-progress",
        ({ payload }) => {
          if (payload.profileId === profile.id && payload.versionId === launchId) {
            trackInstallProgress(payload);
          }
        },
      );
      unlistenProcessStarted = await listen<MinecraftProcessStarted>(
        "minecraft-process-started",
        ({ payload }) => {
          if (payload.profileId === profile.id && payload.versionId === launchId) {
            setIsMinecraftRunning(true);
            setActiveInstallProgress(null);
          }
        },
      );
      await invoke("launch_minecraft_profile", {
        profileId: profile.id,
        versionId: launchId,
        offlineUsername: minecraftAccount ? null : offlineUsername,
        server: server ?? null,
      });
    } catch (error) {
      setLaunchError(
        `Le lancement a échoué : ${error instanceof Error ? error.message : String(error)}`,
      );
    } finally {
      unlistenProgress?.();
      unlistenProcessStarted?.();
      setActiveLaunchProfileId(null);
      setIsMinecraftRunning(false);
      setActiveInstallProgress(null);
    }
  }

  function selectProfile(profile: Profile) {
    setSelectedProfileId(profile.id);
    try {
      window.localStorage.setItem(SELECTED_PROFILE_KEY, profile.id);
      setStorageError(null);
    } catch {
      setStorageError(
        "Le profil est sélectionné pour cette session, mais ce choix n’a pas pu être enregistré.",
      );
    }
  }

  async function deleteProfile(deleteFiles: boolean) {
    if (!profileToDelete || isDeletingProfile) return;
    if (
      activeInstallProfileId !== null ||
      activeLaunchProfileId !== null ||
      installingModId !== null ||
      isRemovingMod ||
      modsLoads > 0
    ) {
      setDeleteProfileError("Attends la fin des opérations en cours avant de supprimer un profil.");
      return;
    }

    const profile = profileToDelete;
    setIsDeletingProfile(true);
    setDeleteProfileError(null);
    try {
      if (deleteFiles) {
        await invoke("remove_profile_files", { profileId: profile.id });
      }

      const nextProfiles = profiles.filter((item) => item.id !== profile.id);
      const wasSelected = selectedProfileId === profile.id;
      setProfiles(nextProfiles);
      if (wasSelected) {
        setSelectedProfileId(null);
        setInstalledMods([]);
        setModResults([]);
        setModsError(null);
        setModsMessage(null);
      }
      try {
        window.localStorage.setItem(PROFILES_KEY, JSON.stringify(nextProfiles));
        if (wasSelected) window.localStorage.removeItem(SELECTED_PROFILE_KEY);
        setStorageError(null);
      } catch {
        setStorageError(
          "Le profil a été retiré de cette session, mais la suppression n’a pas pu être enregistrée. Il peut réapparaître au redémarrage.",
        );
      }
      setProfileToDelete(null);
    } catch (error) {
      setDeleteProfileError(
        `Suppression impossible : ${errorMessage(error)}. Certains fichiers ont peut-être déjà été supprimés ; le profil est conservé.`,
      );
    } finally {
      setIsDeletingProfile(false);
    }
  }

  const viewCopy: Record<View, { title: string; subtitle: string }> = {
    home: {
      title: "Ton espace de jeu",
      subtitle: "Retrouve tes profils et prépare ta prochaine partie.",
    },
    profiles: {
      title: "Tes profils",
      subtitle: "Un profil par façon de jouer, avec ses propres réglages.",
    },
    mods: {
      title: "Mods & packs",
      subtitle: "La gestion des mods et des modpacks sera construite ici.",
    },
    servers: {
      title: "Serveurs",
      subtitle: "Enregistre tes serveurs et rejoins-les en un clic.",
    },
  };

  return (
    <div className="app-shell">
      <aside className="sidebar" inert={profileToDelete !== null || serverToDelete !== null}>
        <a className="brand" href="#" onClick={() => setActiveView("home")}>
          <span className="brand-mark" aria-hidden="true">
            N
          </span>
          <span className="brand-name">
            NEKHIA<span>LAUNCHER</span>
          </span>
        </a>

        <div className="nav-section-label">ESPACE DE JEU</div>
        <nav className="navigation" aria-label="Navigation principale">
          {navigation.map((item) => (
            <button
              className={`nav-item ${activeView === item.id ? "active" : ""}`}
              key={item.id}
              onClick={() => setActiveView(item.id)}
              type="button"
            >
              <span className="nav-icon" aria-hidden="true">
                {item.icon}
              </span>
              {item.label}
              {item.id === "profiles" && profiles.length > 0 && (
                <span className="nav-count">{profiles.length}</span>
              )}
            </button>
          ))}
        </nav>

        <div className="sidebar-bottom">
          <div className="sidebar-status">
            <span className="status-dot" />
            <span>Launcher en préparation</span>
          </div>
          <p>Construit pour tes mondes.</p>
        </div>
      </aside>

      <main className="main-content" inert={profileToDelete !== null || serverToDelete !== null}>
        <header className="topbar">
          <div className="breadcrumb">
            NEKHIA <span>/</span>{" "}
            {navigation.find((item) => item.id === activeView)?.label}
          </div>
          <div className="platform-badge">
            <span className="platform-dot" />
            Windows en priorité
          </div>
        </header>

        <div className="page-content">
          <section className="page-heading">
            <div>
              <p className="eyebrow">MINECRAFT JAVA EDITION</p>
              <h1>{viewCopy[activeView].title}</h1>
              <p className="page-subtitle">{viewCopy[activeView].subtitle}</p>
            </div>
            {activeView === "profiles" && (
              <button
                className="button button-primary"
                onClick={() => setIsProfileDialogOpen(true)}
                type="button"
              >
                <span aria-hidden="true">＋</span> Nouveau profil
              </button>
            )}
          </section>

          {storageError && (
            <div className="notice" role="alert">
              <span aria-hidden="true">!</span>
              {storageError}
            </div>
          )}
          {versionError && (
            <div className="notice" role="alert">
              <span aria-hidden="true">!</span>
              {versionError}
            </div>
          )}
          {installError && (
            <div className="notice" role="alert">
              <span aria-hidden="true">!</span>
              {installError}
            </div>
          )}
          {launchError && (
            <div className="notice" role="alert">
              <span aria-hidden="true">!</span>
              {launchError}
            </div>
          )}
          {authError && (
            <div className="notice" role="alert">
              <span aria-hidden="true">!</span>
              {authError}
            </div>
          )}

          {activeView === "home" && (
            <div className="home-layout">
              <section className="welcome-card">
                <div className="welcome-orbit orbit-one" />
                <div className="welcome-orbit orbit-two" />
                <div className="welcome-content">
                  <p className="eyebrow light">TON PROCHAIN MONDE T’ATTEND</p>
                  <h2>Joue à ta façon.</h2>
                  <p>
                    Crée des profils séparés pour passer de la survie au PvP,
                    sans mélanger tes configurations.
                  </p>
                  <button
                    className="button button-light"
                    onClick={() =>
                      profiles.length > 0
                        ? setActiveView("profiles")
                        : setIsProfileDialogOpen(true)
                    }
                    type="button"
                  >
                    {profiles.length > 0
                      ? "Voir mes profils"
                      : "Créer mon premier profil"}
                    <span aria-hidden="true">→</span>
                  </button>
                </div>
                <div className="welcome-art" aria-hidden="true">
                  <div className="pixel-sun" />
                  <div className="pixel-mountain mountain-back" />
                  <div className="pixel-mountain mountain-front" />
                  <div className="pixel-ground" />
                </div>
                <div className="welcome-tag">TON AVENTURE, TES RÈGLES</div>
              </section>

              <section className="overview-grid" aria-label="Aperçu du launcher">
                <article className="overview-card profile-overview">
                  <div className="card-topline">
                    <span className="card-icon green-icon">▣</span>
                    <span className="card-label">PROFIL SÉLECTIONNÉ</span>
                  </div>
                  {selectedProfile ? (
                    <>
                      <h3>{selectedProfile.name}</h3>
                      <p>
                        {selectedProfile.installedVersionId ===
                        (selectedProfile.versionId || latestRelease)
                          ? `Minecraft ${selectedProfile.installedVersionId} installé`
                          : selectedProfile.versionId || latestRelease
                            ? `Minecraft ${selectedProfile.versionId || latestRelease}`
                            : "Version à choisir"}
                      </p>
                    </>
                  ) : (
                    <>
                      <h3>Aucun profil</h3>
                      <p>Crée un profil pour commencer.</p>
                    </>
                  )}
                  <button
                    className="text-button"
                    onClick={() => setActiveView("profiles")}
                    type="button"
                  >
                    Gérer les profils <span aria-hidden="true">→</span>
                  </button>
                </article>

                <article className="overview-card">
                  <div className="card-topline">
                    <span className="card-icon purple-icon">✳</span>
                    <span className="card-label">MODS & PACKS</span>
                  </div>
                  <h3>À construire</h3>
                  <p>Fabric, Forge et packs de mods.</p>
                  <button
                    className="text-button"
                    onClick={() => setActiveView("mods")}
                    type="button"
                  >
                    Découvrir <span aria-hidden="true">→</span>
                  </button>
                </article>

                <article className="overview-card">
                  <div className="card-topline">
                    <span className="card-icon blue-icon">◉</span>
                    <span className="card-label">SERVEURS</span>
                  </div>
                  <h3>À construire</h3>
                  <p>Rejoindre ou héberger une partie.</p>
                  <button
                    className="text-button"
                    onClick={() => setActiveView("servers")}
                    type="button"
                  >
                    Découvrir <span aria-hidden="true">→</span>
                  </button>
                </article>
              </section>

              <section className="launch-bar">
                <div className="launch-copy">
                  <span className="launch-icon" aria-hidden="true">
                    ▶
                  </span>
                  <div>
                    <strong>
                      {minecraftAccount
                        ? `Connecté en tant que ${minecraftAccount.name}`
                        : selectedProfile
                        ? `Prêt à lancer ${selectedProfile.name} ?`
                        : "Prêt pour la suite ?"}
                    </strong>
                    <span>
                      {minecraftAccount
                        ? "Compte Minecraft Java authentifié sur cet appareil."
                        : isDesktopApp
                          ? "La connexion s’ouvre dans ton navigateur, sans saisir ton mot de passe dans le launcher."
                          : "La connexion Microsoft sera disponible dans l’application bureau."}
                    </span>
                  </div>
                </div>
                {minecraftAccount ? (
                  <button
                    className="button button-outline"
                    onClick={() => void signOutOfMinecraft()}
                    type="button"
                  >
                    Se déconnecter
                  </button>
                ) : (
                  <button
                    className="button button-primary"
                    disabled={!isDesktopApp || isAuthenticating}
                    onClick={() => void signInWithMicrosoft()}
                    type="button"
                  >
                    {isAuthenticating
                      ? "Connexion en cours…"
                      : isDesktopApp
                        ? "Se connecter avec Microsoft"
                        : "Connexion dans l’application bureau"}
                  </button>
                )}
                {!minecraftAccount && (
                  <div className="offline-mode">
                    {offlineUsername ? (
                      <>
                        <span>Mode test hors ligne : {offlineUsername}</span>
                        <button
                          className="button button-outline"
                          onClick={() => setOfflineUsername(null)}
                          type="button"
                        >
                          Quitter
                        </button>
                      </>
                    ) : (
                      <>
                        <input
                          aria-label="Pseudo hors ligne"
                          maxLength={16}
                          onChange={(event) => setOfflineDraft(event.target.value)}
                          onKeyDown={(event) => {
                            if (event.key === "Enter") enableOfflineMode();
                          }}
                          placeholder="Pseudo de test"
                          value={offlineDraft}
                        />
                        <button
                          className="button button-outline"
                          disabled={!isDesktopApp}
                          onClick={enableOfflineMode}
                          type="button"
                        >
                          Mode test hors ligne
                        </button>
                      </>
                    )}
                  </div>
                )}
              </section>
            </div>
          )}

          {activeView === "profiles" && (
            <section className="profiles-section">
              {!isStorageLoaded ? (
                <div className="empty-state">
                  <span className="empty-symbol" aria-hidden="true">
                    ◌
                  </span>
                  <h2>Chargement des profils…</h2>
                </div>
              ) : profiles.length === 0 ? (
                <div className="empty-state">
                  <span className="empty-symbol" aria-hidden="true">
                    ▣
                  </span>
                  <h2>Tout commence par un profil</h2>
                  <p>
                    Sépare tes installations pour garder tes mondes, mods et
                    réglages bien organisés.
                  </p>
                  <button
                    className="button button-primary"
                    onClick={() => setIsProfileDialogOpen(true)}
                    type="button"
                  >
                    <span aria-hidden="true">＋</span> Créer un profil
                  </button>
                </div>
              ) : (
                <div className="profile-grid">
                  {profiles.map((profile) => {
                    const versionId = profile.versionId || latestRelease || "";
                    const isInstalling = activeInstallProfileId === profile.id;
                    const isLaunching = activeLaunchProfileId === profile.id;
                    const isInstalled = isProfileInstalled(profile, versionId);
                    const progress =
                      (isInstalling || isLaunching) &&
                      activeInstallProgress?.profileId === profile.id
                        ? activeInstallProgress
                        : null;
                    const overallPercent = progress?.percent ?? null;

                    return (
                      <article
                        className={`profile-card ${profile.id === selectedProfileId ? "selected" : ""}`}
                        key={profile.id}
                      >
                      <div className="profile-card-art" aria-hidden="true">
                        <div className="profile-cube">
                          <span />
                        </div>
                        <span className="profile-version">
                          {versionId
                            ? `${(profile.loader ?? "vanilla") === "vanilla" ? "" : `${(profile.loader ?? "").toUpperCase()} · `}MINECRAFT ${versionId}`
                            : "VERSION À CHOISIR"}
                        </span>
                      </div>
                      <div className="profile-card-content">
                        <div className="profile-card-heading">
                          <h2>{profile.name}</h2>
                          {profile.id === selectedProfileId && (
                            <span className="selected-label">SÉLECTIONNÉ</span>
                          )}
                        </div>
                        <p>
                          Créé le{" "}
                          {new Date(profile.createdAt).toLocaleDateString(
                            "fr-FR",
                          )}
                          {isInstalled ? " · installé" : ""}
                        </p>
                        <label
                          className="profile-version-label"
                          htmlFor={`profile-version-${profile.id}`}
                        >
                          Version de Minecraft
                        </label>
                        <select
                          className="profile-version-select"
                          disabled={
                            isLoadingVersions ||
                            minecraftVersions.length === 0 ||
                            activeInstallProfileId !== null ||
                            activeLaunchProfileId !== null
                          }
                          id={`profile-version-${profile.id}`}
                          onChange={(event) =>
                            updateProfileVersion(
                              profile.id,
                              event.currentTarget.value,
                            )
                          }
                          value={versionId}
                        >
                          {isLoadingVersions && (
                            <option value="">Chargement des versions…</option>
                          )}
                          {!isLoadingVersions &&
                            minecraftVersions.length === 0 && (
                              <option value="">Versions indisponibles</option>
                            )}
                          {minecraftVersions.map((version) => (
                            <option key={version.id} value={version.id}>
                              {version.id}
                              {version.id === latestRelease
                                ? " — dernière version"
                                : ""}
                            </option>
                          ))}
                        </select>
                        <label
                          className="profile-version-label"
                          htmlFor={`profile-loader-${profile.id}`}
                        >
                          Loader de mods
                        </label>
                        <select
                          className="profile-version-select"
                          disabled={
                            activeInstallProfileId !== null ||
                            activeLaunchProfileId !== null ||
                            Boolean(profile.pendingPack)
                          }
                          id={`profile-loader-${profile.id}`}
                          onChange={(event) =>
                            updateProfileLoader(
                              profile.id,
                              event.currentTarget.value as Loader,
                            )
                          }
                          value={profile.loader ?? "vanilla"}
                        >
                          {LOADERS.map((loader) => (
                            <option key={loader.id} value={loader.id}>
                              {loader.label}
                            </option>
                          ))}
                        </select>
                        {profile.pendingPack === "pvp" && (
                          <p className="mods-hint">
                            Pack PvP : choisis ta version, puis installe le profil.
                            Les mods compatibles seront téléchargés avec Minecraft.
                          </p>
                        )}
                        {progress && (
                          <div
                            aria-live="polite"
                            className="profile-install-progress"
                            role="status"
                          >
                            <span>{getInstallProgressLabel(progress)}</span>
                            <div
                              className={`install-bar ${overallPercent === null ? "indeterminate" : ""}`}
                              aria-hidden="true"
                            >
                              {overallPercent !== null && (
                                <div
                                  className="install-bar-fill"
                                  style={{ width: `${overallPercent}%` }}
                                />
                              )}
                            </div>
                            <small>
                              {overallPercent !== null && `${overallPercent} %`}
                              {(progress.completed ?? 0) > 0 &&
                                ` · ${progress.completed} fichiers traités`}
                            </small>
                          </div>
                        )}
                        {(!isInstalled || isInstalling) && (
                        <button
                          className="button button-primary profile-install-button"
                          disabled={
                            !isDesktopApp ||
                            !versionId ||
                            isLoadingVersions ||
                            activeInstallProfileId !== null ||
                            activeLaunchProfileId !== null
                          }
                          onClick={() => void installProfile(profile)}
                          type="button"
                        >
                          {!isDesktopApp
                            ? "Disponible dans l’application bureau"
                            : isInstalling
                            ? "Installation en cours…"
                            : `Installer Minecraft ${versionId || "…"}`}
                        </button>
                        )}
                        {isInstalled && !isInstalling && (
                        <button
                          className="button button-primary profile-launch-button"
                          disabled={
                              !isDesktopApp ||
                              !canLaunch ||
                              isLoadingVersions ||
                              activeInstallProfileId !== null ||
                              activeLaunchProfileId !== null
                          }
                          onClick={() => void launchProfile(profile)}
                          type="button"
                        >
                          {!isDesktopApp
                              ? "Disponible dans l’application bureau"
                              : !canLaunch
                                ? "Connexion requise"
                                : isLaunching
                                  ? isMinecraftRunning
                                    ? "Minecraft est en cours…"
                                    : progress
                                      ? getInstallProgressLabel(progress)
                                      : "Démarrage de Minecraft…"
                                  : `Jouer à Minecraft ${versionId}`}
                        </button>
                        )}
                        <button
                          className={
                            profile.id === selectedProfileId
                              ? "button button-outline selected-button"
                              : "button button-outline"
                          }
                          onClick={() => selectProfile(profile)}
                          type="button"
                        >
                          {profile.id === selectedProfileId
                            ? "Profil actif"
                            : "Sélectionner ce profil"}
                        </button>
                        <details className="profile-manage">
                        <summary>Gérer</summary>
                        <div className="profile-actions">
                        {isInstalled && !isInstalling && (
                          <button
                            className="button button-outline"
                            disabled={
                              !isDesktopApp ||
                              !versionId ||
                              isLoadingVersions ||
                              activeInstallProfileId !== null ||
                              activeLaunchProfileId !== null
                            }
                            onClick={() => void installProfile(profile)}
                            type="button"
                          >
                            Réparer
                          </button>
                        )}
                        <button
                          className="button button-outline"
                          disabled={!isDesktopApp}
                          onClick={() => void openProfileFolder(profile)}
                          type="button"
                        >
                          Dossier
                        </button>
                        <button
                          className="button button-outline profile-delete-button"
                          disabled={
                            activeInstallProfileId !== null ||
                            activeLaunchProfileId !== null ||
                            installingModId !== null ||
                            isRemovingMod ||
                            modsLoads > 0
                          }
                          onClick={() => {
                            setDeleteProfileError(null);
                            setProfileToDelete(profile);
                          }}
                          type="button"
                        >
                          Supprimer
                        </button>
                        </div>
                        </details>
                      </div>
                    </article>
                    );
                  })}
                </div>
              )}
            </section>
          )}

          {activeView === "mods" && (
            <section className="mods-section">
              <p className="eyebrow">PACKS PRÉDÉFINIS</p>
              <div className="pack-card">
                <div>
                  <h2>Pack PvP</h2>
                  <p>
                    Un profil Fabric séparé avec Toggle Sprint et Armor HUD.
                    Le sprint s’active avec une touche configurable en jeu.
                  </p>
                  <p>
                    Choisis une version compatible après création. Les mods
                    requis seront installés automatiquement.
                  </p>
                </div>
                <button
                  className="button button-outline"
                  disabled={
                    !isDesktopApp ||
                    !isStorageLoaded ||
                    activeInstallProfileId !== null ||
                    activeLaunchProfileId !== null
                  }
                  onClick={createPvpProfile}
                  type="button"
                >
                  Créer un profil PvP
                </button>
              </div>
              <p className="eyebrow">MODS</p>
              <h2>
                {selectedProfile
                  ? `Mods de « ${selectedProfile.name} »`
                  : "Mods"}
              </h2>
              {!selectedProfile ? (
                <p className="mods-hint">
                  Sélectionne d’abord un profil dans l’onglet Profils.
                </p>
              ) : !canManageMods ? (
                <p className="mods-hint">
                  {isDesktopApp
                    ? "Choisis un loader (Fabric, Quilt, Forge ou NeoForge) sur ce profil (onglet Profils) pour installer des mods."
                    : "La gestion des mods est disponible dans l’application bureau."}
                </p>
              ) : (
                <>
                  <p className="mods-hint">
                    Minecraft {modsVersionId} ·{" "}
                    {LOADERS.find((item) => item.id === modsLoader)?.label} — source :
                    Modrinth. Le profil doit être réinstallé avec ce loader
                    avant de lancer le jeu.
                  </p>
                  <form className="mods-search" onSubmit={searchMods}>
                    <input
                      aria-label="Rechercher un mod"
                      onChange={(event) => setModsQuery(event.target.value)}
                      placeholder="Rechercher un mod (ex. sodium)"
                      value={modsQuery}
                    />
                    <button
                      className="button button-primary"
                      disabled={isSearchingMods}
                      type="submit"
                    >
                      {isSearchingMods ? "Recherche…" : "Rechercher"}
                    </button>
                  </form>
                </>
              )}
              {modsError && (
                <p className="mods-error" role="alert">
                  {modsError}
                </p>
              )}
              {modsMessage && <p className="mods-message">{modsMessage}</p>}

              {canManageMods && modResults.length > 0 && (
                <ul className="mod-list">
                  {modResults.map((hit) => (
                    <li className="mod-row" key={hit.projectId}>
                      {hit.iconUrl ? (
                        <img alt="" className="mod-icon" src={hit.iconUrl} />
                      ) : (
                        <span className="mod-icon" aria-hidden="true" />
                      )}
                      <div className="mod-info">
                        <strong>{hit.title}</strong>
                        <span>
                          par {hit.author} ·{" "}
                          {hit.downloads.toLocaleString("fr-FR")}{" "}
                          téléchargements
                        </span>
                        <span>{hit.description}</span>
                      </div>
                      <button
                        className="button button-outline"
                        disabled={installingModId !== null}
                        onClick={() => void installMod(hit)}
                        type="button"
                      >
                        {installingModId === hit.projectId
                          ? "Installation…"
                          : "Installer"}
                      </button>
                    </li>
                  ))}
                </ul>
              )}

              {selectedProfile && isDesktopApp && (
                <>
                  <h3>Mods installés ({installedMods.length})</h3>
                  {installedMods.length === 0 ? (
                    <p className="mods-hint">Aucun mod dans ce profil.</p>
                  ) : (
                    <ul className="mod-list">
                      {installedMods.map((installed) => (
                        <li className="mod-row" key={installed.fileName}>
                          <div className="mod-info">
                            <strong>{installed.fileName}</strong>
                            <span>
                              {(installed.size / (1024 * 1024)).toFixed(2)} Mo
                            </span>
                          </div>
                          <button
                            className="button button-outline"
                            disabled={isRemovingMod || installingModId !== null}
                            onClick={() => void removeMod(installed.fileName)}
                            type="button"
                          >
                            Supprimer
                          </button>
                        </li>
                      ))}
                    </ul>
                  )}
                </>
              )}
            </section>
          )}

          {activeView === "servers" && (
            <section className="servers-section">
              <form className="mods-search" onSubmit={addServer}>
                <input
                  aria-label="Nom du serveur"
                  maxLength={40}
                  onChange={(event) => setServerName(event.target.value)}
                  placeholder="Nom (ex. Mon serveur)"
                  value={serverName}
                />
                <input
                  aria-label="Adresse du serveur"
                  maxLength={260}
                  onChange={(event) => setServerAddress(event.target.value)}
                  placeholder="Adresse (ex. play.exemple.fr:25565)"
                  value={serverAddress}
                />
                <button
                  className="button button-primary"
                  disabled={!serverName.trim() || !serverAddress.trim()}
                  type="submit"
                >
                  Ajouter
                </button>
              </form>
              {serversError && (
                <p className="mods-error" role="alert">
                  {serversError}
                </p>
              )}
              {servers.length === 0 ? (
                <p className="mods-hint">Aucun serveur enregistré.</p>
              ) : (
                <>
                  <p className="mods-hint">
                    {selectedProfile
                      ? `Profil utilisé pour rejoindre : ${selectedProfile.name}.`
                      : "Sélectionne un profil installé pour rejoindre un serveur."}
                  </p>
                  <ul className="mod-list">
                    {servers.map((server) => {
                      const serverVersionId =
                        selectedProfile?.versionId || latestRelease || "";
                      const canJoin =
                        isDesktopApp &&
                        canLaunch &&
                        selectedProfile !== null &&
                        isProfileInstalled(selectedProfile, serverVersionId) &&
                        activeInstallProfileId === null &&
                        activeLaunchProfileId === null;

                      return (
                        <li className="mod-row" key={server.id}>
                          <div className="mod-info">
                            <strong>{server.name}</strong>
                            <span>{server.address}</span>
                          </div>
                          <button
                            className="button button-primary"
                            disabled={!canJoin}
                            onClick={() =>
                              selectedProfile &&
                              void launchProfile(selectedProfile, server.address)
                            }
                            type="button"
                          >
                            Rejoindre
                          </button>
                          <button
                            className="button button-outline"
                            disabled={activeLaunchProfileId !== null}
                            onClick={() => setServerToDelete(server)}
                            type="button"
                          >
                            Supprimer
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                </>
              )}
            </section>
          )}
        </div>
      </main>

      {serverToDelete && (
        <div
          className="dialog-backdrop"
          onKeyDown={(event) => {
            if (event.key === "Escape") setServerToDelete(null);
          }}
        >
          <section
            aria-labelledby="delete-server-title"
            aria-modal="true"
            className="profile-dialog"
            role="dialog"
          >
            <p className="eyebrow">SUPPRESSION</p>
            <h2 id="delete-server-title">Supprimer « {serverToDelete.name} » ?</h2>
            <p className="dialog-description">
              Le serveur {serverToDelete.address} sera retiré de ta liste.
            </p>
            <div className="delete-profile-actions">
              <button
                autoFocus
                className="button button-outline"
                onClick={() => setServerToDelete(null)}
                type="button"
              >
                Annuler
              </button>
              <button
                className="button button-danger"
                onClick={() => {
                  persistServers(servers.filter((item) => item.id !== serverToDelete.id));
                  setServerToDelete(null);
                }}
                type="button"
              >
                Supprimer
              </button>
            </div>
          </section>
        </div>
      )}

      {profileToDelete && (
        <div
          className="dialog-backdrop"
          onKeyDown={(event) => {
            if (event.key === "Escape" && !isDeletingProfile) setProfileToDelete(null);
          }}
        >
          <section
            aria-labelledby="delete-profile-title"
            aria-describedby="delete-profile-description"
            aria-modal="true"
            className="profile-dialog"
            role="dialog"
          >
            <p className="eyebrow">SUPPRESSION</p>
            <h2 id="delete-profile-title">Supprimer « {profileToDelete.name} » ?</h2>
            <p className="dialog-description" id="delete-profile-description">
              Tu peux conserver son dossier, ou supprimer définitivement ses mondes,
              mods et réglages. Les fichiers Minecraft partagés ne sont pas supprimés.
              Un dossier conservé ne sera plus accessible depuis la liste des profils.
            </p>
            {deleteProfileError && <p className="mods-error" role="alert">{deleteProfileError}</p>}
            <div className="delete-profile-actions">
              <button
                autoFocus
                className="button button-outline"
                disabled={isDeletingProfile}
                onClick={() => setProfileToDelete(null)}
                type="button"
              >
                Annuler
              </button>
              <button
                className="button button-outline"
                disabled={isDeletingProfile}
                onClick={() => void deleteProfile(false)}
                type="button"
              >
                Supprimer le profil, garder les fichiers
              </button>
              <button
                className="button button-danger"
                disabled={!isDesktopApp || isDeletingProfile}
                onClick={() => void deleteProfile(true)}
                type="button"
              >
                {isDeletingProfile ? "Suppression…" : "Supprimer le profil et ses fichiers"}
              </button>
            </div>
          </section>
        </div>
      )}

      {isProfileDialogOpen && (
        <div
          className="dialog-backdrop"
          onKeyDown={(event) => {
            if (event.key === "Escape") {
              setIsProfileDialogOpen(false);
            }
          }}
          onMouseDown={(event) => {
            if (event.target === event.currentTarget) {
              setIsProfileDialogOpen(false);
            }
          }}
        >
          <section
            aria-labelledby="profile-dialog-title"
            aria-modal="true"
            className="profile-dialog"
            role="dialog"
          >
            <button
              aria-label="Fermer"
              className="dialog-close"
              onClick={() => setIsProfileDialogOpen(false)}
              type="button"
            >
              ×
            </button>
            <p className="eyebrow">NOUVELLE INSTALLATION</p>
            <h2 id="profile-dialog-title">Créer un profil</h2>
            <p className="dialog-description">
              Choisis un nom pour reconnaître facilement cette configuration.
            </p>
            <form onSubmit={createProfile}>
              <label htmlFor="profile-name">Nom du profil</label>
              <input
                autoFocus
                id="profile-name"
                maxLength={32}
                onChange={(event) => setProfileName(event.currentTarget.value)}
                placeholder="Ex. Survie entre amis"
                required
                value={profileName}
              />
              <div className="dialog-actions">
                <button
                  className="button button-outline"
                  onClick={() => setIsProfileDialogOpen(false)}
                  type="button"
                >
                  Annuler
                </button>
                <button
                  className="button button-primary"
                  disabled={!profileName.trim()}
                  type="submit"
                >
                  Créer le profil
                </button>
              </div>
            </form>
          </section>
        </div>
      )}
    </div>
  );
}

export default App;
