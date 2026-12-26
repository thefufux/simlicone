# Protocole de coulée test

But : savoir si Simlicone prédit la bonne disposition des couleurs, et quel réglage corriger sinon.

On coule trois disques plats de deux couleurs, blanc et bleu foncé :

| Coulée | Contenant | Ce qu'elle vérifie |
|---|---|---|
| **A1** | Bleu au fond, blanc au-dessus | Où finit ce qui sort en dernier |
| **A2** | Identique à A1 | L'écart normal entre deux coulées faites à la main |
| **B** | Moitié bleue côté bec, moitié blanche à l'opposé | Où finit ce qui était près du bec |

Ne saute pas A2 : sans elle, impossible de dire si un écart vient du logiciel ou du geste.

## 1. Matériel

- **Silicone :** environ 420 g au total (3 × 121 g, plus les pertes de mélange), pour une densité de 1,1. La fiche technique doit donner la viscosité **du mélange** (A + B) et la densité.
- **Pigments :** blanc et bleu foncé, dosés au même pourcentage, pour garder la même viscosité.
- **Moule :** une boîte ronde à fond plat et parois droites, de 90 mm de diamètre intérieur et d'au moins 20 mm de haut. Pour l'imprimer : [disque-90x15-moule.stl](disque-90x15-moule.stl) (cavité de 20 mm, dessous plat). Un fond transparent est idéal : tu verras le dessous sans attendre le démoulage.
- **Gobelet :** 80 mm de diamètre en haut, 60 mm au fond, 100 mm de haut.
- **Autres :** balance au gramme, règle, chronomètre ou téléphone pour filmer, support pour poser le poignet, cloison rigide pour l'essai B (carton plastifié découpé au profil du gobelet).

Vérifie sur un petit échantillon que le silicone prend bien au contact de la boîte : certains matériaux empêchent les silicones au platine de durcir.

### Ton moule ou ton gobelet a d'autres dimensions

C'est sans problème, mais refais la prédiction **avant** de couler :

1. Crée le disque à tes cotes (diamètre intérieur x épaisseur voulue, en mm) :

   ```powershell
   cargo run --release -p simlicone-cli -- --disque 100x15 out/mon-disque.stl
   ```

2. Ouvre `essai-A.simlicone`, puis importe ton disque avec « Ouvrir un modèle… ». Les couleurs sont conservées.
3. Saisis les dimensions du gobelet, la viscosité et la densité, choisis la finesse « Fine » et lance le calcul.
4. Enregistre sous un nouveau nom, puis fais de même avec `essai-B.simlicone` (gobelet de 160 mm de diamètre au maximum).

Les chiffres des parties 4 et 5 ne valent que pour les dimensions ci-dessus : remplace-les alors par ceux de ton calcul.

## 2. Préparer

1. Trace un repère sur le bord du moule. Tu verseras **vers** ce repère, le gobelet du côté opposé.
2. Marque le centre du moule. C'est là que le filet doit tomber.
3. Mets le moule de niveau.
4. Pèse le gobelet vide.
5. Mélange le silicone, sépare-le en deux et colore chaque moitié. Note l'heure du mélange.
6. Coule dans le premier tiers du temps de travail indiqué sur la fiche : ensuite, le silicone s'épaissit et la viscosité saisie n'est plus la bonne.

**Remplir le gobelet pour A1 et A2 :** 60,5 g de bleu au fond, puis 60,5 g de blanc versés doucement sur le dos d'une cuillère.

**Remplir le gobelet pour B :** place la cloison au milieu, en travers du sens de versement. Remplis les deux côtés en même temps, 60,5 g de bleu côté bec et 60,5 g de blanc à l'opposé, puis retire la cloison lentement, à la verticale.

Photographie le dessus du gobelet avant de verser. Pèse-le plein.

## 3. Verser

Filme la coulée de profil, avec la règle dans le champ. Entraîne-toi d'abord à vide.

1. Tiens le bec à **100 mm** au-dessus du moule, à l'aplomb du centre.
2. Penche le gobelet jusqu'à environ 60° : le silicone arrive au bord.
3. Continue lentement et régulièrement pour vider en **20 s** :

   | Temps | 0 s | 5 s | 10 s | 15 s | 20 s |
   |---|---|---|---|---|---|
   | Inclinaison | 61° | 65° | 70° | 75° | 85° |

4. Penche ensuite jusqu'à 135° en 1 s, laisse égoutter **8 s**, puis retire le gobelet.
5. Ne racle pas le gobelet et ne bouge plus le moule.
6. Pèse le gobelet vidé.

Ce que chaque imprécision change, d'après le calcul :

| Écart | Effet | Exigence |
|---|---|---|
| Point de chute décalé de 10 mm | Le motif du dessous se décale d'environ 9 mm | Forte : vise à 3 mm près |
| Durée de 14 à 28 s | Presque rien dessous, motif du dessus modifié | Moyenne |
| Chute de 50 à 200 mm | Faible | Faible |

**Note si le filet s'enroule sur lui-même** comme du miel. Le logiciel ne calcule pas cet enroulement.

## 4. Relever

Démoule après durcissement complet. Photographie chaque face bien à plat, de l'aplomb, avec la règle et le repère visibles.

| Mesure | Prédiction | A1 | A2 | B |
|---|---|---|---|---|
| Viscosité du mélange (cps) | 5 000 | | | |
| Densité (g/cm³) | 1,1 | | | |
| Temps depuis le mélange (min) | | | | |
| Silicone versé dans le gobelet (g) | 121 | | | |
| Durée de versement (s) | 20 | | | |
| Hauteur de chute (mm) | 100 | | | |
| Écart du filet au centre (mm) | 0 | | | |
| Filet enroulé (oui / non) | non calculé | | | |
| **Silicone resté dans le gobelet (g)** | environ 17 | | | |
| **A : diamètre du disque bleu, dessous (mm)** | 30 à 46, bord flou | | | |
| **A : décalage de ce disque (mm)** | moins de 2 | | | |
| **B : côté bleu, dessous et dessus** | côté gobelet | | | |

## 5. Comparer

![Prédictions des essais A et B](predictions.png)

Place le repère du moule à droite. Pour le dessous, retourne d'abord ta photo en miroir : la planche le montre comme vu à travers la pièce.

**Fiable**, car stable quelle que soit la finesse du calcul :
- **A, dessous :** un disque bleu centré, entouré de blanc jusqu'au bord.
- **B, dessous et dessus :** le bleu, pris côté bec, finit du côté **opposé** au sens de versement, donc côté gobelet.

**Indicatif seulement :** le détail du motif du dessus, les anneaux et les petites taches. Ils changent avec la finesse : ne règle rien d'après eux.

Le disque bleu mesure 48 mm en Normale et 46 en Fine. Le vrai paraîtra sans doute plus petit : un film du premier silicone versé, le blanc, reste collé au fond et recouvre le bleu, de plus en plus mince vers le centre. D'après le calcul, le bleu commence à environ 0,3 mm du fond sur un disque de 36 mm, et à 0,1 mm sur un disque de 25 mm. Ce que tu verras dépend donc de l'opacité de ton blanc. Note si le bleu est net ou voilé ; s'il est peu visible, coupe le disque en deux et mesure le bleu à 3 mm du fond : le calcul y prévoit 67 à 70 mm.

### Lire le résultat

Compare d'abord A1 et A2. Un écart avec la prédiction ne compte que s'il est nettement plus grand que l'écart entre ces deux coulées.

| Constat | Cause probable | Quoi faire |
|---|---|---|
| Plus de 21 g restés dans le gobelet | Silicone plus épais que prévu, ou égouttage trop court | Vérifier la fiche et l'âge du mélange, augmenter la viscosité saisie |
| Moins de 14 g restés | Silicone plus fluide que prévu | Baisser la viscosité saisie |
| Motif entier décalé | Filet hors du centre | Saisir le vrai point de versement et recalculer |
| A : aucun bleu centré, ni dessous ni à la coupe | Le logiciel décrit mal le remplissage | M'envoyer photos et vidéo : aucun réglage ne corrige cela |
| B : bleu du mauvais côté | Le logiciel décrit mal le trajet dans le filet, ou erreur de repère | Vérifier le repère sur la vidéo, puis m'envoyer le tout |
| Tout concorde, sauf le dessus | Attendu | Rien |

Change **un seul réglage à la fois**, à partir d'une valeur mesurée. Ajuster plusieurs réglages jusqu'à ce que l'image ressemble ne prouverait rien.

Repère pour la viscosité, mêmes conditions, finesse Brouillon : il reste environ 15 g à 3 500 cps, 18 g à 5 000 cps et 21 g à 7 000 cps.

## 6. Verdict

- **Validé :** les deux points fiables sont vrais sur A1, A2 et B, et le reste du gobelet est entre 14 et 21 g.
- **À calibrer :** les dispositions sont bonnes, mais les quantités ou les tailles diffèrent.
- **À corriger dans le logiciel :** une disposition est fausse sur A1 **et** A2, ou sur B avec un repère vérifié.

Trois coulées ne valident que cette forme et ce silicone. Un moule étroit ou profond demandera son propre essai.

Pour l'analyse, dépose les photos, la vidéo et le tableau rempli dans `docs/coulee-test/resultats/`.
