# Tester l’interface de Reliquat

## Vérifier une modification

Depuis la racine du dépôt, exécuter `just check`, puis `just visual`. La seconde commande requiert Python 3 et les dépendances habituelles du projet. Elle ne requiert ni session graphique, ni pilote GPU, ni navigateur pour calculer les rendus. Cargo peut devoir télécharger ses dépendances si elles ne sont pas encore en cache.

Ouvrir [la galerie locale](../target/visual/index.html) après le test. Le fichier contient toutes les images. Les filtres changent la langue et le thème. Si des captures diffèrent, le rapport commence par afficher les écarts de toutes les variantes côte à côte. Décocher « Écarts uniquement » pour explorer le reste. Un échec de compilation ou de simulation avant la génération du rapport laisse en place le dernier rapport complet.

## Ce que couvre la suite

Les tests utilisent les mêmes fonctions de vue que le panneau COSMIC. Le programme construit les widgets avec le moteur Iced de la révision libcosmic épinglée et les dessine avec Tiny-Skia. Les vues partagent une surface de 360 × 660 pixels logiques. Le fond s’adapte au contenu. Les captures excluent la zone transparente sous les menus courts. Un clic dans cette zone doit fermer le menu. Le positionnement absolu sur les écrans reste à vérifier sous COSMIC.

La suite vérifie la surface de 360 × 660 et compare les pixels avant et après un mouvement de molette. Les accueils 01, 20, 24 et 52 doivent rester immobiles. Les vues longues 09 et 34 doivent défiler avec un en-tête fixe. Le test de navigation Échap appelle le gestionnaire de l’application sans passer par le compositeur.

Chaque scénario est rendu en français et en anglais, avec les thèmes COSMIC clair et sombre par défaut.

- 01 à 06 couvrent l’accueil, les réglages, les sources, l’affichage, les alertes et les diagnostics.
- 07 à 12 montrent la connexion Claude à renouveler, le choix de la carte, les règles par quota, le défilement, l’inventaire et les tokens.
- 13 à 19 couvrent les seuils, le quota restant, les modèles chargés, la lecture seule, les sources indisponibles, la collecte suspendue et une configuration invalide.
- 20 à 22 vérifient le rendu à 125 %, un quota mensuel isolé et une semaine ancienne avec une session récente.
- 23 à 26 couvrent la mémoire libre, deux comptes actifs, deux seuils critiques avec un modèle en mémoire et Ollama seul avec les quotas masqués.
- 57 à 61 couvrent les sondes GPU, le placement partiel, la lecture seule et les estimations de VRAM pour deux contextes. Les commandes de modèles sont testées sur un serveur simulé.
- 55 et 56 couvrent le budget, le rythme récent, le risque, le comparatif de période et les notifications prédictives.
- 53 et 54 vérifient la confirmation avant suppression des noms et l’avertissement lors d’un export nominatif.
- 52 vérifie l’âge commun aux deux quotas et une seule carte graphique.
- 27 à 30 montrent une source partiellement à jour, les prochaines tentatives, la prévisualisation combinée et la confirmation de déchargement.
- 31 vérifie le dernier relevé et l’abonnement dans le diagnostic Codex. L’accueil est testé avec l’ancien réglage Codex déplié.
- 32 vérifie les noms de modèles et leurs identifiants DRM dans le diagnostic GPU.
- 48 à 51 couvrent les deux formats d’export, la confirmation, le disque plein et les noms de modèles Ollama. Les clics simulés ne créent aucun fichier utilisateur.
- 43 à 47 montrent l’indicateur du panneau et les sélections de l’accueil, y compris la sélection vide.
- 41 et 42 couvrent les mesures locales, avec et sans noms de modèles, et la variation de VRAM après déchargement simulé.
- 33 à 40 vérifient la première ouverture sans historique, les courbes et le rythme, les compteurs, le filtrage par modèle, les réglages, le manque de relevés, les erreurs et la confirmation de suppression. Les tests de clic vérifient les messages sans activer de base réelle.
- Les deux orientations du panneau sont vérifiées séparément. Le test détecte les pixels de contenu qui atteignent le bord latéral.

La suite injecte des événements de souris et de clavier dans les widgets. Elle vérifie la navigation, les interrupteurs, le choix du profil et de la source, les chevrons et la protection du déchargement Ollama. Les commandes susceptibles de persister un changement ou de contacter un service sont inspectées sans être exécutées.

Le programme de test utilise un dossier personnel temporaire vide, des dates fixes en UTC, des mesures fictives et des icônes système. Il ne valide pas les clics Wayland, les polices et thèmes personnalisés, le pilote graphique, le placement du popup, les infobulles ou les notifications du bureau réel.

## Relire les écarts

Une capture ajoutée, manquante ou différente renvoie un code non nul. La comparaison porte sur les PNG générés. Les polices, le moteur de rendu, le thème d’icônes ou l’encodeur PNG peuvent modifier les fichiers sur une autre machine. Vérifier ces éléments avant de conclure à un défaut de l’applet.

Pour une modification voulue, examiner les deux langues et les deux thèmes, puis lancer `just visual-accept`. Cette commande refait les rendus et s’arrête si les nouvelles images diffèrent de celles du rapport examiné. Elle remplace ensuite les références dans `crates/applet/tests/visual/`. Relancer `just visual` et relire le diff Git avant de valider les fichiers. Les tests ordinaires ne réécrivent jamais les références.

Pour ajouter une vue, compléter les scénarios dans `crates/applet/src/app/visual_tests.rs` et sa légende dans `scripts/visual.py`. Les coordonnées de clic sont en pixels logiques. En cas de déplacement volontaire d’une commande, vérifier sa position et la cible du clic avant d’adapter le test.

Les scénarios 62 à 65 couvrent l’accueil, le détail, les réglages et l’état injoignable du serveur Ollama distant.

Les scénarios 66 à 69 vérifient les nouveaux quotas à l’accueil, les groupes Antigravity, l’inventaire LM Studio et le budget de la clé OpenRouter.

Le scénario 70 vérifie la détection locale et la distinction entre un lanceur Copilot et sa CLI.

Les scénarios 02 à 10 vérifient les onglets fixes des réglages, les options dépliées et le retour depuis une fiche.
