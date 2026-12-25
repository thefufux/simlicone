# Simlicone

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
   - **Verser** : déposer un volume précis à un endroit, en colonne ou en tache.
   - **Pinceau** : peindre dans le volume, sur une coupe de côté ou à plat.
   - **Bâtonnet** : tracer un trajet qui étire et marbre les couleurs.

Ctrl+Z annule, Ctrl+Y rétablit. La liste « Couleurs à préparer » donne le volume et la masse de chaque couleur, retouches comprises. Une couleur déposée remplace celle qui se trouvait là : le volume total ne change pas.

4. Enregistrer (Ctrl+S) dans un fichier `.simlicone`. Il contient la pièce, les réglages, les couleurs et le résultat : il se rouvre sans refaire le calcul.
5. Exporter :
   - **Image** : PNG à fond transparent, dans la vue actuelle.
   - **Modèle** : PLY ou OBJ, une couleur par sommet, aux coordonnées du fichier d'origine. Le PLY est le plus largement compatible ; un OBJ coloré n'est pas lu partout.

Le curseur « Lissage des veines » efface le grain plus fin que la maille ; il ne change pas la coulée.

## Coulée test

Le [protocole](docs/coulee-test/PROTOCOLE.md) explique comment comparer le calcul à trois vraies coulées, avec les projets et les prédictions à comparer.

## État

Fait : solveur GPU, coulée par gobelet incliné, retourné ou percé, import STL/OBJ, moule et avertissements, interface 3D, éditeur de couleurs avec annulation, projets, exports.
À faire : calibration sur de vraies coulées (protocole prêt).

Essais sans interface : `cargo run -p simlicone-cli -- --model exemple --out out/essai` (`--mode retourne`, ou `--mode trou --trou 15`).
