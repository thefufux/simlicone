# Simlicone

Simulation de motifs de couleur dans une coulée de silicone. Rust, Windows, GPU via `wgpu`. Interface, messages et commentaires en français.

## Principe
La couleur n'influence pas l'écoulement : on simule une fois, chaque particule garde son origine dans le contenant, et changer une couleur ne fait que relire ces origines. Ne jamais moyenner des origines (fausses couleurs aux replis) : moyenner les couleurs.

## Crates
- `core` : contenant, silicone, unités (mm, mm³). `geometry` : voxels. `sim` : solveur et coulée. `cli` : essais et mesures. `app` (paquet `simlicone`) : interface egui et rendu.
- `sim/src/solver.wgsl` travaille en voxels et secondes ; `Particle` et `Params` doivent garder la même disposition que dans `solver.rs`.
- `wgpu` doit rester à la version majeure exigée par `eframe`.

## Couleurs
- `Design` (`core`) = palette + couches + liste de retouches (`Edit`), rejouées dans l'ordre par `Builder`, qui garde les étapes récentes pour annuler vite. `Contents` est le volume d'indices obtenu.
- `Edit::Add` ajoute du silicone : `Deposit` (`core`) écarte celui en place dans sa tranche et le fait monter, volumes conservés. Modèle géométrique, pas une simulation. Le total reste fixé : l'ajout est retiré des couches, et `squeeze` réduit les versements au-delà de 95 %.
- `Edit::Pour` est l'ancien versement, qui remplace la couleur : ne plus en créer, mais le garder pour les anciens projets.
- Un trait de pinceau fait avant un versement est abaissé d'autant (`Contents::full`), pour remonter avec les couches.
- `Editor` (`app`) ne dépend pas du rendu : ses tests rejouent de vrais gestes de souris sans GPU.
- Couleur transparente (`Editor.clear`, `palette[i].w`) : affichage seul, hors historique et projet. `liquid` (`scene.wgsl`) suit alors le regard dans la texture du contenu jusqu'à la première couleur opaque. Sans transparence, l'image doit rester identique au pixel près.
- Le bâtonnet dérive d'une fonction de courant (volumes conservés) ; il ne simule pas le silicone.

## Fiabilité (disque 90x15, sans vraie coulée à ce jour)
- Stable selon la maille : disposition au-dessous, côté du motif, reste dans le gobelet (15,5 à 16,5 ml), disque de l'essai A mesuré à hauteur égale. Instable : motif du dessus (16 à 30 % de la face change), anneaux.
- Un film du premier silicone versé reste collé au fond : le diamètre vu dessous dépend de la hauteur de lecture (36 mm à 0,3 mm, 25 mm à 0,1 mm). Comparer deux mailles à hauteur égale, pas sur l'image.
- Défaut connu : il manque de la matière dans le premier quart de voxel contre le fond (densité 0,97 en bas).
- Protocole et prédictions : `docs/coulee-test/`. Les refaire si le solveur change.

## Résultat souhaité (`recipe.rs` dans `sim`, `wish.rs` dans `app`)
- Aucune simulation inverse : les points peints reportent leur demande sur l'origine des particules voisines, et la note d'un contenant est une somme par particule. Couches par programmation dynamique, versements un par un puis replacés.
- `Design.wish` est dans le repère du fichier de la pièce (`Placement` fait le passage au moule) ; il ne change jamais `Contents`. Une nouvelle pièce l'efface, historique compris.
- La recherche et `Contents::add` utilisent le même `Deposit`. Le score affiché vient du vrai `Contents`, pas de la note.
- `Pour.share` (`recipe.rs`) est la part du silicone présent une fois versé : verser ensuite réduit son volume sans déformer le reste. `COARSE` sert à trier les versements, `GRID` à noter : sans la première, une recherche prend jusqu'à 44 s au lieu de 5.
- « Au plus précis » (`exact`) : chaque case prend la couleur la plus demandée autour d'elle ; le résultat est un `Edit::Exact`, grille en coordonnées réduites qui remplace tout ce qui précède, sur lequel on peut encore verser, peindre ou touiller. Mesuré comme ci-dessous : 94 à 100 % sur sa maille, 55 à 98 % sur l'autre (disque dessus le plus bas). `SPREAD` de 0,4 à 4 mm n'y change presque rien.
- Poids d'une couleur : aire^-0,75 au total. À 0,5, une petite tache est ignorée ; à 1, le fond se dégrade.
- L'aperçu affiche les points de surface comme des particules, par `pattern` ; la teinte libre est la dernière de la palette.
- Mesuré (exemple, incliné, recette trouvée en Normale puis jugée en Fine) : moitiés 88 à 93 %, tache dessous 89 %, disque dessous 84 %, disque dessus 62 %. Avec les anciens versements, qui remplaçaient la couleur, les moitiés montaient à 95 %, mais la recette n'était pas versable. Sur sa propre maille, une recette obtient 80 à 96 % : ce chiffre seul est flatteur. Retourné, Brouillon et Normale ne s'accordent pas (53 % sur deux moitiés en x).
- Mesurer : `--out` une fois par maille, puis `--recette dossier --note autre --dx-note maille`, sans refaire la coulée.

## Projets et exports
- `project.rs` (`app`) : `.simlicone` = zip (JSON + tableaux binaires). Tout champ ajouté au JSON doit garder les anciens fichiers lisibles (`serde(default)`) ou augmenter `VERSION`. `version_for` écrit la plus ancienne version qui suffit : un nouvel `Edit` doit y figurer. `load` valide tout ce qu'il lit.
- `export.rs` : maillage affiné puis coloré par `SurfaceMap::color`.
- L'état « modifié » vient de la comparaison avec `Saved` : y ajouter tout nouveau réglage enregistré.

## Préréglages
- `presets.rs` (`app`) : contenants et silicones fournis (constantes) et personnels (`%APPDATA%\Simlicone\prereglages.json`, commun aux projets). Le projet ne garde que les valeurs : le nom affiché est retrouvé en les comparant.
- Un fichier illisible est signalé et jamais remplacé. Les limites viennent de `container_ok` et `silicone_ok` (`project.rs`).
- Les silicones fournis reprennent les fiches techniques du fabricant : ne pas en ajouter de mémoire.

## Solveur
APIC sur grille MAC : viscosité implicite (contrainte complète, Chebyshev), pression incrémentale (gradient conjugué). Gobelet fixe, c'est la gravité qui tourne. Le filet n'est pas simulé : `pour::stream` le reconstruit.
- La correction de densité est indispensable : sans elle, la matière se tasse là où tombe le filet.
- Le filet est élargi à 2 voxels de rayon : à 1, le motif se brouille ; de 2 à 3, presque rien ne change. Il garde sa vitesse de chute : son élan écrase le tas ; sans lui, une colonne monte jusqu'au plafond du domaine.
- Pas de temps : 5 ms (gobelet), 2,5 ms (remplissage), 5 ms (nivellement). À 5 ms pendant le remplissage, le motif devient moucheté.
- `glide` déplace les particules avec adhérence aux parois. Sans lui, elles glissent au fond et le motif dépend de la maille.
- `Mold::from_mesh` ajuste la maille pour que le bord tombe entre deux voxels : utiliser `mold.grid.dx`, pas la valeur demandée.
- Les parois du moule montent de 6 voxels au-dessus du bord pour que l'excédent se nivelle.
- `SurfaceMap::color` et `pattern` (`scene.wgsl`) font le même calcul : les modifier ensemble.

## Modes de coulée (`Method`)
- Incliné : `stream` refait un filet rond. Retourné : `dump` fait tomber chaque particule depuis son point de sortie. Trou : `pierce` perce le fond, puis `stream`. `pivot` donne le point du gobelet tenu au-dessus du moule, `lift` soulève le gobelet pendant le demi-tour.
- Le mode incliné ne doit pas changer d'un bit quand on touche aux autres : comparer `traceurs.bin` (CLI, `--out`) avant et après.
- Repères, disque 90x15 : le trou suit la loi de Sampson à 20 % près (`left_above_hole`, sortie à l'air libre) tant que le niveau est haut ; le retourné laisse 37 à 40 ml à 5000 cps, un film de paroi conforme à racine(nu z / g t), d'où la marge de 45 %.
- Trou : le motif moucheté en Brouillon vient de veines plus fines que la maille (il s'affine avec elle), pas du pas de temps.
- Non simulé : l'air piégé dans le gobelet retourné, le bouchon qu'on retire.

## Animation de la coulée
- `film.rs` (`sim`) : une piste par domaine (gobelet, moule), positions sur 16 bits, 5 images/s, 600 Mo au plus par piste ; non enregistré dans le projet. Une bille disparaît du gobelet à l'instant `leave.w`, où celle du moule prend le relais (`place_in_cup` et `place`, `scene.wgsl`).
- Le filet est reconstruit en chute libre depuis le bec : la nappe s'y resserre par simple fondu, ce n'est pas un calcul.
- `surface.rs` : surface lisse calculée à l'écran (profondeur des billes, contours, lissage, couleurs voisines, puis `surface` dans `scene.wgsl`). La dernière passe de lissage, pixel par pixel, efface la trame des passes larges ; près d'un bord, la gaussienne se resserre au lieu d'être coupée, sinon des stries apparaissent.
- Contours (`vote`) : chaque pixel prend la couche désignée par ses voisins, couche par couche depuis l'œil (un seul vote pour toutes crée de fausses remontées près du filet). `JUMP` doit rester large : à 1,2 voxel, une surface vue de biais se découpe en fausses couches et se troue. `uniform_around` évite ce vote loin des bords : sans lui, 24 images/s en Fine au lieu de 60. Une goutte isolée est effacée de l'affichage, pas du calcul.
- Un curseur egui avec `fixed_decimals` fige la lecture (il arrondit la valeur).

## Commandes
- `cargo test` (GPU requis)
- `cargo run -p simlicone -- [modèle] --capture out/a.png [--normale] [--angle -1] [--mode incline|retourne|trou] [--outil batonnet] [--transparent 1,3] [--souhait voulu|obtenu [--precis]] [--animation 12 [--sans-gobelet]] [--export out/base]` : calcule, enregistre une image de la fenêtre et quitte.
- `cargo run -p simlicone-cli -- --pour 5 --drain 3 --out out/x` ; `--against out/ref` compare à une coulée de même maille et même volume. `--faces out/ref` compare les faces des essais A et B entre deux finesses.
