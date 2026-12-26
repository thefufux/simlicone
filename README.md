# Simlicone

> [!WARNING]
> This application is entirely vibecoded

## Description

Simlicone est un logiciel permettant de simuler les possibles résultats de motifs suite à une coulée.

## Fonctionnement

L'utilisateur renseigne les informations de base :
- Modèle 3D du résultat final (STL ou OBJ, en mm)
- Sens de coulée (le moule est ouvert en haut)
- Taille du contenant en mm :
  - Contenant rond (cylindre) :
    - Diamètre
    - Hauteur
    - Diamètre du fond (pour un contenant évasé)
- Viscosité du silicone (cps)
- Densité du silicone (g/cm3)
- Versement :
  - Mode : **incliné** (par le bord, peu à peu), **retourné** (d'un coup) ou **trou au fond** (diamètre du trou)
  - Hauteur de chute, durée, point de versement
  - Marge de perte (silicone resté dans le contenant)

Le logiciel calcule ensuite le volume de silicone nécessaire puis affiche un aperçu du résultat final (rendu) et un éditeur du silicone liquide dans son contenant. L'utilisateur peut ensuite ajouter ou retirer des couleurs dans le silicone présent dans le contenant et voir en temps réel le résultat final après coulée.

## Limites

- Toutes les couleurs partagent la même densité et la même viscosité.
- Le résultat est plausible, pas exact : les veines plus fines que la maille (1,5 à 2 mm) ne sont pas reproduites.
- Durcissement, bulles et vibrations sont ignorés.
- Contenant retourné : l'air entre librement. Un gobelet qui « glougloute » se viderait moins vite. Il reste aussi beaucoup de silicone sur la paroi, d'où une marge de perte de 45 % par défaut.
- Trou au fond : le trou est ouvert d'un coup, et un silicone très visqueux peut ne pas finir de couler dans le temps donné (le logiciel le signale).

## Utilisation

```powershell
cargo run --release -p simlicone
```

1. Ouvrir un modèle STL ou OBJ (ou le glisser dans la fenêtre) et vérifier la face en haut.
2. Régler le contenant, le silicone et le versement, puis lancer le calcul (environ 1 min en finesse normale).
   Des préréglages remplissent le contenant et le silicone. « Ajouter… » crée les tiens, disponibles dans tous tes projets. Les dimensions fournies sont indicatives : mesure ton contenant.
3. Composer les couleurs du contenant. La pièce se met à jour en direct, sans nouveau calcul :
   - **Couches** : couleur, proportion et ordre.
   - **Verser** : ajouter un volume précis à un endroit, en colonne ou en tache. Il écarte le silicone en place et fait monter le niveau.
   - **Pinceau** : peindre dans le volume, sur une coupe de côté ou à plat.
   - **Bâtonnet** : tracer un trajet qui étire et marbre les couleurs.

Pour voir l'intérieur du contenant, clique sur **Transparent** à côté d'une ou plusieurs couleurs : l'aperçu les traverse et montre les autres en volume. C'est un simple réglage d'affichage : ni la pièce, ni le projet n'en dépendent.

Ctrl+Z annule, Ctrl+Y rétablit. La liste « Couleurs à préparer » donne le volume et la masse de chaque couleur, retouches comprises. Le volume total est fixé par la pièce et la marge : ce que tu verses est retiré des couches, qui gardent leurs proportions. Dans un ancien projet, les versements marqués d'un astérisque remplacent encore la couleur en place ; le projet garde ainsi son aspect.

### Partir du résultat souhaité

Au lieu de composer le contenant, tu peux peindre la pièce que tu veux :

1. Dans l'onglet **Résultat souhaité**, peins la pièce au clic gauche (clic droit pour tourner). Une zone laissée grise est libre : moins tu en demandes, plus la recette a de chances d'être fidèle.
2. Calcule la coulée si ce n'est pas déjà fait : la recette dépend du trajet du silicone, donc du contenant, du silicone et du versement choisis.
3. **Trouver la recette** remplace le contenu du contenant par des couches, puis des colonnes et des taches dans l'ordre affiché (volume et position). Ctrl+Z rend l'ancien contenu. Suis les volumes affichés : d'abord les couches, puis chaque versement au point indiqué. La façon dont un versement écarte le reste est un modèle géométrique, pas un calcul d'écoulement : le vrai geste sera moins net.
   Avant de chercher, choisis le but :
   - **Recette réalisable** : des couches et quelques versements, que tu peux refaire à la main.
   - **Au plus précis** : le contenu le plus fidèle au résultat souhaité, calculé point par point. Ses couleurs sont trop emmêlées pour être versées : il montre ce que cette coulée permet au mieux. Pour en voir l'intérieur, ouvre **Pinceau** et déplace la coupe.
4. Compare avec **Pièce démoulée**. Le logiciel affiche la part de la zone peinte qui a la bonne couleur, au total et par couleur. Ce score suit tes retouches.

Si le score est bas, change le versement (mode, point, durée), recalcule, puis relance la recherche. Les grandes zones sortent bien ; un texte ou un logo précis, en général non. Le dessus de la coulée est la face la moins fiable. Le score vaut pour le calcul, pas pour une vraie coulée.

### Enregistrer et exporter

4. Enregistrer (Ctrl+S) dans un fichier `.simlicone`. Il contient la pièce, les réglages, les couleurs et le résultat : il se rouvre sans refaire le calcul.
5. Exporter :
   - **Image** : PNG à fond transparent, dans la vue actuelle.
   - **Modèle** : PLY ou OBJ, une couleur par sommet, aux coordonnées du fichier d'origine. Le PLY est le plus largement compatible ; un OBJ coloré n'est pas lu partout.

Le curseur « Lissage des veines » efface le grain plus fin que la maille ; il ne change pas la coulée.

## Coulée test

Le [protocole](docs/coulee-test/PROTOCOLE.md) explique comment comparer le calcul à trois vraies coulées, avec les projets et les prédictions à comparer.

## État

Fait : solveur GPU, coulée par gobelet incliné, retourné ou percé, import STL/OBJ, moule et avertissements, interface 3D, éditeur de couleurs avec annulation, recherche du contenant à partir du résultat souhaité, projets, exports.
À faire : calibration sur de vraies coulées (protocole prêt).

Essais sans interface : `cargo run -p simlicone-cli -- --model exemple --out out/essai` (`--mode retourne`, ou `--mode trou --trou 15`).
