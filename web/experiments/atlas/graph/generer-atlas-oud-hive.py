#!/usr/bin/env python3
"""Génère et contrôle le jeu de projets Oud Hive (Python 3.10 ou plus récent)."""

import argparse
from collections import Counter, defaultdict
from dataclasses import dataclass
from datetime import date, timedelta
import hashlib
from itertools import combinations
import json
import math
from pathlib import Path
import random
import re


SEED = "oud-hive-atlas-v1"
SNAPSHOT = date(2026, 12, 3)
PROJECT_COUNT = 500

CATEGORIES = {
    "terre-vivante": "Terre vivante",
    "climat-territoires": "Climat et territoires",
    "ville-mobilites": "Ville et mobilités",
    "energie": "Énergie",
    "agriculture-alimentation": "Agriculture et alimentation",
    "sante-solidarites": "Santé et solidarités",
    "culture-transmission": "Culture et transmission",
    "sciences-ouvertes": "Sciences ouvertes",
    "numerique-commun": "Numérique et communs",
    "economie-circulaire": "Économie circulaire",
}

# Chaque ligne associe un phénomène, des sources plausibles et quatre terrains.
# Les sujets sont en français et utilisent des espaces pour servir aussi de tags.
CORPUS = """
eaux-cotieres|terre-vivante|Écoutes du littoral|le paysage sonore sous-marin lors des changements de marée|des extraits d'hydrophones et des relevés de marée|séparer les passages de bateaux des sons biologiques|hydroacoustique,bruit anthropique,marees,milieux aquatiques,faune,capteurs|Baie de Somme;Estuaire de la Gironde;Rade de Brest;Passage du Gois
dunes|terre-vivante|Dunes en mouvement|le recul des dunes après les tempêtes|des orthophotos et des profils levés à pied|retrouver les mêmes transects après chaque coup de vent|erosion,littoral,tempetes,imagerie,cartographie,sols|Dune du Pilat;Baie d’Audierne;Presqu’île d’Arvert;Quiberon
mares|terre-vivante|Mares sentinelles|les dates de reproduction des amphibiens|des feuilles de comptage nocturne et des prises de son|prendre en compte les visites sans détection|faune,milieux aquatiques,bioacoustique,phenologie,science participative|Brenne;Dombes;Sologne;Plaine des Maures
trames-nocturnes|terre-vivante|Corridors de nuit|les ruptures de continuité pour les chauves-souris|des enregistrements ultrasonores et des inventaires de luminaires|séparer l’effet de la météo de celui de l’éclairage|faune,bioacoustique,eclairage,habitats,bruit anthropique,cartographie|Vallée de Chevreuse;Sillon mosellan;Bocage vendéen;Ouest lyonnais
flore-friches|terre-vivante|Flore des friches|la colonisation des friches par les plantes pionnières|des inventaires floristiques et des photographies géolocalisées|tenir compte des tontes irrégulières et des parcelles inaccessibles|flore,habitats,sols,science participative,friches|Saint-Étienne;Pantin;Roubaix;Mulhouse
poissons-migrateurs|terre-vivante|Passes et migrations|le franchissement des seuils par les poissons migrateurs|des comptages en passe et des relevés de débit|documenter les périodes de panne du compteur|faune,milieux aquatiques,debits,capteurs,continuite ecologique|Adour;Aulne;Allier;Dordogne
ilots-chaleur|climat-territoires|Rues fraîches|les écarts de chaleur nocturne entre rues voisines|des parcours thermiques et des relevés d’ombrage|rendre comparables les mesures faites à des heures différentes|chaleur,capteurs,vegetation urbaine,espace public,cartographie|Nîmes;Grenoble;Tours;Lille
crues-rapides|climat-territoires|Vigie des crues|les montées rapides des petits cours d’eau|des pluviomètres et des hauteurs d’eau horodatées|gérer les trous de mesure pendant les orages|debits,pluie,milieux aquatiques,alerte,capteurs,tempetes|Cévennes;Bassin de l’Yzeron;Vallée de la Roya;Pays basque intérieur
feux-paysages|climat-territoires|Lisières sèches|l’assèchement des lisières exposées aux incendies|des images satellitaires et des observations de végétation|valider les secteurs où l’ombre fausse les indices|imagerie,secheresse,habitats,alerte,forets|Maures;Cévennes méridionales;Corbières;Landes de Gascogne
enneigement|climat-territoires|Neige de versant|le décalage de la fonte selon l’exposition des versants|des images de webcams et des relevés de hauteur de neige|distinguer brouillard, neige fraîche et zones sans visibilité|imagerie,montagne,capteurs,phenologie,debits|Chartreuse;Vercors;Queyras;Aubrac
qualite-air|climat-territoires|Air de quartier|les pics de particules près des grands axes|des mesures de particules et des observations de trafic|recalibrer les capteurs lors des épisodes très humides|capteurs,exposition,trafic,sante environnementale,alerte|Vallée de l’Arve;Marseille;Strasbourg;Rouen
velo-quotidien|ville-mobilites|Cyclables du quotidien|les points de rupture des trajets à vélo|des traces de parcours et des relevés d’intersections|repérer les détours que les traces seules expliquent mal|trafic,cartographie,accessibilite,espace public,velo|Rennes;Angers;Bordeaux;Lyon
trajets-scolaires|ville-mobilites|Chemins d’école|les traversées piétonnes sur les trajets scolaires|des marches exploratoires et des comptages aux passages piétons|couvrir les horaires et rues peu représentés|accessibilite,espace public,education,trafic,science participative|Dijon;Montreuil;Nantes;Metz
correspondances|ville-mobilites|Correspondances fiables|les correspondances manquées aux heures creuses|des horaires théoriques et des historiques de passage|distinguer un retard isolé d’un défaut récurrent du service|horaires,transport collectif,accessibilite,files attente,trafic|Clermont-Ferrand;Le Mans;Brest;Orléans
quais-accessibles|ville-mobilites|Quais sans marche|l’accès aux quais avec une poussette ou un fauteuil|des fiches d’ascenseurs et des relevés de cheminement|prendre en compte les pannes et les entrées secondaires|accessibilite,handicap,transport collectif,cartographie,services publics|Paris-Est;Saint-Denis;Lille-Flandres;Toulouse-Matabiau
livraisons|ville-mobilites|Tournées de quartier|l’occupation des zones de livraison en centre-ville|des journaux de tournée et des relevés d’occupation|inclure les petites tournées qui échappent au suivi automatique|logistique,trafic,espace public,horaires,commerce local|Avignon;Centre de Bordeaux;Nancy;Montpellier
solaire-toits|energie|Toitures productives|les variations de production solaire entre toits voisins|des courbes d’onduleurs et des masques d’horizon|quantifier l’effet des ombres portées sur les mesures hivernales|solaire,production electrique,capteurs,batiments,cartographie|Arles;Alès;Valence;Aix-en-Provence
chaleur-reseaux|energie|Boucles de chaleur|les pertes de chaleur dans les réseaux de quartier|des courbes de température et des journaux de sous-stations|comparer des réseaux mesurés à des pas de temps différents|chaleur,capteurs,batiments,maintenance,consommation|Besançon;Saint-Ouen;Grenoble;Vénissieux
bati-sobre|energie|Bâtiments sobres|les usages électriques hors occupation des bâtiments|des relevés de compteurs et des calendriers d’ouverture|éliminer les fermetures exceptionnelles de la comparaison|batiments,consommation,horaires,capteurs,service public|Limoges;Poitiers;Rennes;Chambéry
bornes|energie|Recharge partagée|les pics de demande sur les bornes mutualisées|des sessions de recharge agrégées et des historiques d’indisponibilité|distinguer les bornes occupées des bornes en panne|consommation,production electrique,trafic,files attente,maintenance|Annecy;Valence;Nice;Belfort
flexibilite|energie|Ateliers flexibles|le déplacement des consommations électriques des petits ateliers|des courbes de charge et des créneaux de production|tenir compte des opérations qui ne peuvent pas être décalées|consommation,production electrique,horaires,ateliers,logistique|Cholet;Fougères;Roanne;Saint-Chamond
irrigation|agriculture-alimentation|Sols et arrosage|l’humidité des sols avant les cycles d’irrigation|des mesures de sondes et des journaux d’arrosage|comparer des sols dont la texture et la profondeur diffèrent|sols,secheresse,capteurs,pluie,irrigation|Comtat Venaissin;Lauragais;Plaine de Crau;Vallée de la Drôme
pollinisateurs|agriculture-alimentation|Fleurs et auxiliaires|la fréquentation des bandes fleuries par les insectes pollinisateurs|des transects d’observation et des calendriers de floraison|ajuster les comparaisons aux heures et conditions de visite|faune,flore,phenologie,science participative,agroecologie|Beauce;Gers;Pays de Caux;Limagne
cantines|agriculture-alimentation|Service sans gaspillage|les restes de repas dans les cantines|des pesées par service et des menus anonymisés|rapporter les restes au nombre réel de repas servis|dechets alimentaires,education,alimentation,mesure,collectivites|Dijon;Mouans-Sartoux;Lorient;Rodez
collecte-fermiere|agriculture-alimentation|Paniers de proximité|les contraintes de collecte pour les petits producteurs|des calendriers de récolte et des historiques de tournée|intégrer les quantités qui varient d’une semaine sur l’autre|logistique,commerce local,alimentation,horaires,collectivites|Perche;Pays d’Auge;Pays de Gex;Causse du Quercy
semences|agriculture-alimentation|Carnets de semences|la réussite des variétés locales selon les conditions de culture|des carnets de jardin et des observations de levée|harmoniser les appellations locales des mêmes variétés|flore,sols,agroecologie,science participative,archives|Anjou;Cévennes;Morvan;Alsace bossue
acces-soins|sante-solidarites|Accès aux soins|les délais pour obtenir un premier rendez-vous|des créneaux publiés et des retours anonymes sur les démarches|inclure les personnes qui abandonnent avant la prise de rendez-vous|acces aux soins,accessibilite,horaires,files attente,services publics|Creuse;Nièvre;Vallée de l’Oise;Quartiers nord de Marseille
chaleur-sante|sante-solidarites|Vigie chaleur et voisinage|l’accès aux lieux frais pendant les vagues de chaleur|des horaires d’ouverture et des cartes de température de rue|vérifier que les lieux recensés sont effectivement ouverts|chaleur,exposition,sante environnementale,accessibilite,services publics|Avignon;Perpignan;Saint-Denis;Montpellier
aidants|sante-solidarites|Cartographie du répit|les possibilités de répit pour les personnes aidantes|des annuaires associatifs et des créneaux de permanence|relever les places momentanément indisponibles|accessibilite,horaires,handicap,cartographie,mediation|Finistère;Charente;Seine-Saint-Denis;Bassin minier du Pas-de-Calais
demarches|sante-solidarites|Démarches accompagnées|les obstacles rencontrés lors d’une demande d’aide|des comptes rendus anonymisés de permanences et des formulaires publics|protéger les situations rares susceptibles d’identifier une personne|services publics,accessibilite,mediation,qualite donnees,documents|Créteil;Roubaix;Vannes;Montluçon
solidarite-alimentaire|sante-solidarites|Frigos solidaires|les écarts entre collecte et distribution de denrées|des arrivées de dons agrégées et des calendriers de permanences|anticiper les collectes tardives sans exposer de données personnelles|alimentation,logistique,dechets alimentaires,horaires,mediation|Lyon;Saint-Nazaire;Trappes;Le Havre
memoires-orales|culture-transmission|Mémoires de quartier|les récits de transformation des quartiers|des entretiens consentis et des cartes anciennes|repérer les noms de lieux qui ont changé selon les générations|archives,voix,cartographie,patrimoine,transcription|Saint-Étienne;Ivry-sur-Seine;Le Creusot;Saint-Nazaire
parlers|culture-transmission|Parlers en partage|les variantes prononcées d’expressions régionales|des enregistrements consentis et des transcriptions alignées|conserver les variantes rares dans les exports|voix,transcription,langues,archives,education|Cornouaille;Pays basque;Camargue;Alsace du Nord
patrimoine-bati|culture-transmission|Façades retrouvées|l’évolution du bâti visible dans les fonds photographiques|des cartes postales reproduites et des relevés contemporains|localiser les photographies malgré les changements d’adresses|patrimoine,batiments,imagerie,archives,cartographie|Albi;Béziers;Calais;Troyes
archives-accessibles|culture-transmission|Fonds lisibles|la consultation de documents mal reconnus par OCR|des images numérisées et des transcriptions corrigées|conserver une trace des passages incertains|archives,documents,transcription,accessibilite,qualite donnees|Nantes;Amiens;Pau;Avignon
mediation-sciences|culture-transmission|Sciences en atelier|la compréhension de graphiques par des publics scolaires|des productions d’élèves anonymisées et des cahiers d’atelier|faire tester les supports à plusieurs niveaux de lecture|education,mediation,accessibilite,visualisation,qualite donnees|Caen;Toulouse;Grenoble;Périgueux
capteurs-citoyens|sciences-ouvertes|Capteurs comparables|la dérive de capteurs environnementaux à bas coût|des relevés côte à côte et des fiches de calibration|repérer les séries qui changent après un remplacement de boîtier|capteurs,mesure,qualite donnees,sante environnementale,science participative|Plaine du Forez;Bassin de Thau;Rouen;Grenoble
observations-incompletes|sciences-ouvertes|Inventaires et lacunes|les biais de couverture dans les inventaires participatifs|des journaux de visite et des inventaires naturalistes|distinguer une visite négative d’une zone jamais prospectée|science participative,faune,flore,cartographie,qualite donnees|Brière;Vallée de la Loue;Bassin de la Loire;Marais poitevin
acoustique-ouverte|sciences-ouvertes|Sons comparables|l’annotation d’enregistrements de terrain bruyants|des clips audio et des annotations horodatées|documenter les événements que les annotateurs confondent le plus|bioacoustique,hydroacoustique,bruit anthropique,voix,annotation,capteurs|Estuaire de la Gironde;Rade de Brest;Vallée de l’Isère;Camargue
observations-ciel|sciences-ouvertes|Nuits mesurées|la luminosité du ciel selon la couverture nuageuse|des mesures de fond de ciel et des journaux météo|écarter les relevés faussés par la Lune ou les nuages bas|eclairage,mesure,capteurs,science participative,cartographie|Quercy;Pic du Midi;Cévennes;Île de Ré
metadonnees|sciences-ouvertes|Données réutilisables|la réutilisation de séries publiées avec des métadonnées incomplètes|des exports publics et des fiches de provenance|retrouver les versions et unités réellement utilisées|qualite donnees,documents,donnees ouvertes,interop,archives|Observatoires de bassin;Laboratoires universitaires;Médiathèques;Réseaux associatifs
cartes-offline|numerique-commun|Cartes hors ligne|l’accès à des cartes dans les zones à faible débit|des fonds vectoriels et des traces d’utilisation volontaires|limiter le poids des mises à jour sur téléphone ancien|cartographie,accessibilite,donnees ouvertes,interop,services publics|Vallée de la Roya;Monts d’Arrée;Morvan;Cévennes
pieces-publiques|numerique-commun|Registres ouverts|la publication de documents administratifs exploitables|des PDF publics et des index de délibérations|conserver le lien entre le document source et son texte extrait|documents,services publics,transcription,donnees ouvertes,interop|Loir-et-Cher;Finistère;Bassin d’Arcachon;Belfort
accessibilite-web|numerique-commun|Services accessibles|les obstacles à la navigation au clavier sur les services courants|des parcours de test et des relevés de composants|suivre les régressions après les mises en production|accessibilite,handicap,services publics,qualite donnees,interop|Médiathèques;Portails de cantine;Sites municipaux;Réseaux de bus
entrepots-associatifs|numerique-commun|Passerelles associatives|les échanges de calendriers entre équipes bénévoles|des calendriers d’essai et des schémas de synchronisation|éviter les doublons quand une équipe modifie un événement partagé|interop,horaires,documents,donnees ouvertes,mediation|Maisons de quartier;Réseaux d’entraide;Tiers-lieux;Maisons des associations
catalogues-locaux|numerique-commun|Catalogues reliés|le rapprochement des fiches publiées dans plusieurs annuaires|des exports publics et des relevés de doublons|distinguer les homonymes des fiches réellement redondantes|qualite donnees,interop,donnees ouvertes,commerce local,annotation|Réseaux de réparation;Producteurs locaux;Vestiaires solidaires;Ateliers partagés
reemploi-materiaux|economie-circulaire|Stocks de chantier|la disponibilité de matériaux issus de la déconstruction|des inventaires de dépose et des calendriers de chantier|tenir compte du stockage limité avant la reprise des pièces|reemploi,logistique,batiments,commerce local,horaires|Bordeaux Métropole;Bassin lyonnais;Plaine Commune;Nantes Métropole
reparation|economie-circulaire|Carnets de réparation|les pannes récurrentes des petits appareils|des fiches d’intervention et des références de pièces|gérer les appareils vendus sous plusieurs appellations|maintenance,reemploi,ateliers,qualite donnees,commerce local|Lille;Auch;Bourg-en-Bresse;Lorient
contenants|economie-circulaire|Boucles de consigne|le taux de retour des contenants réemployables|des mouvements de lots et des historiques de collecte|reconnaître les contenants rendus dans un autre point de vente|logistique,reemploi,commerce local,alimentation,mesure|Alsace;Bassin de Rennes;Pays nantais;Drôme provençale
compost|economie-circulaire|Compost de quartier|la montée en température des bacs de compost partagés|des relevés thermiques et des fiches de dépôt|distinguer une mesure basse normale d’un bac qui ne démarre pas|dechets alimentaires,capteurs,sols,chaleur,science participative|Montreuil;Grenoble;Besançon;Bordeaux
textiles|economie-circulaire|Seconde trame|l’orientation des textiles collectés vers le réemploi|des pesées de collecte et des fiches de tri agrégées|séparer les débouchés selon l’état des textiles|reemploi,logistique,ateliers,mesure,collectivites|Roubaix;Cholet;Troyes;Castres
"""


@dataclass(frozen=True)
class Theme:
    id: str
    category_id: str
    name: str
    focus: str
    sources: str
    challenge: str
    subjects: tuple[str, ...]
    sites: tuple[str, ...]


@dataclass(frozen=True)
class Classification:
    label: str
    title: str
    methods: tuple[str, ...]
    descriptions: tuple[str, ...]


CLASSIFICATIONS = {
    "observatoire": Classification("Observatoire", "Observatoire", ("suivi temporel", "mesure"), (
        "Sur le secteur « {site} », l’équipe suit {focus} au fil des saisons en croisant {sources}. Les points de suivi sont choisis pour {challenge}.",
        "Le suivi de terrain concerne {focus}. Le carnet du secteur « {site} » réunit {sources} avec un protocole pour {challenge}.",
    )),
    "jeu-de-donnees": Classification("Jeu de données", "Données", ("qualite donnees", "donnees ouvertes"), (
        "Ce jeu rassemble {sources} pour étudier {focus} sur le secteur « {site} ». Le guide de réutilisation explique comment {challenge}.",
        "L’équipe documente {sources} dans un jeu versionné consacré à {focus}. Le site « {site} » fournit un premier lot qui aide à {challenge}.",
    )),
    "outil": Classification("Outil logiciel", "Outil", ("visualisation", "interop"), (
        "Un outil de consultation rapproche {sources} pour explorer {focus}. La version testée sur le terrain « {site} » propose des contrôles pour {challenge}.",
        "Le logiciel permet de filtrer et d’exporter {sources} lors d’une enquête sur {focus}. Pour l’équipe de terrain (« {site} »), la priorité est de {challenge}.",
    )),
    "modele": Classification("Modèle ou simulation", "Modèle", ("modelisation", "incertitude"), (
        "Le modèle utilise {sources} pour représenter {focus}. Dans le secteur « {site} », une analyse de sensibilité aide à {challenge}.",
        "L’équipe étudie {focus} en combinant {sources}. Le modèle est confronté aux données du secteur « {site} » et révisé pour {challenge}.",
    )),
    "etude": Classification("Étude comparative", "Étude", ("evaluation", "incertitude"), (
        "L’étude compare plusieurs périodes sur le terrain « {site} » afin de mieux comprendre {focus}. Elle croise {sources} et décrit les corrections nécessaires pour {challenge}.",
        "Une équipe locale a réuni {sources} pour étudier {focus}. Son rapport sur le secteur « {site} » examine comment {challenge}.",
    )),
    "protocole": Classification("Protocole de collecte", "Protocole", ("mesure", "qualite donnees"), (
        "Ce protocole détaille comment recueillir et contrôler {sources} pour étudier {focus}. L’essai sur le terrain « {site} » précise les consignes pour {challenge}.",
        "Le groupe de terrain du secteur « {site} » publie une méthode pour documenter {focus}. Le protocole montre comment exploiter {sources} pour {challenge}.",
    )),
    "ressource-pedagogique": Classification("Ressource pédagogique", "Atelier", ("education", "mediation"), (
        "Les participants explorent {focus} en travaillant sur {sources}. L’atelier s’appuie sur le cas « {site} » et montre comment {challenge}.",
        "Le kit d’atelier fait découvrir {focus} à partir d’exercices sur {sources}. L’exemple du secteur « {site} » donne des pistes pour {challenge}.",
    )),
}

CLASS_SELECTION_WEIGHTS = (10, 9, 8, 4, 6, 5, 3)
# Ces choix traversent les domaines et différencient les projets d'une même famille.
FOCUSES = (
    (("couverture", "données manquantes"), "L’équipe consigne les lieux et périodes qui restent sans données."),
    (("répétabilité", "mesures répétées"), "Une partie du travail est refaite par une deuxième équipe pour vérifier que les résultats concordent."),
    (("échantillons réduits", "incertitude"), "Les résultats fondés sur peu d’observations sont signalés séparément."),
    (("comparaison temporelle", "saisonnalité"), "Le calendrier prévoit une comparaison entre deux périodes contrastées de l’année."),
    (("correction manuelle", "revue croisée"), "Deux personnes examinent ensemble les cas que les règles habituelles traitent mal."),
    (("protocole léger", "saisie mobile"), "Une fiche courte utilisable sur téléphone est testée pour faciliter les retours du terrain."),
    (("réutilisation", "formats ouverts"), "Les résultats intermédiaires sont publiés dans un format que d’autres équipes peuvent reprendre."),
    (("traçabilité", "versions"), "Chaque jeu d’essai conserve la date de collecte, la version des sources et les modifications apportées."),
    (("variabilité spatiale", "comparaison locale"), "Le projet compare les secteurs séparément avant de produire un résultat d’ensemble."),
    (("coûts de collecte", "plan d’échantillonnage"), "L’équipe note le temps requis pour chaque relevé afin d’identifier les observations à maintenir en priorité."),
    (("contre-exemples", "annotation"), "Un dossier d’exemples ambigus accompagne les résultats pour montrer où les interprétations divergent."),
    (("visualisation", "médiation"), "Une restitution courte est relue par des personnes qui découvrent le sujet."),
    (("licences", "documentation"), "Les conditions de réutilisation sont vérifiées pour chaque source avant diffusion."),
    (("contrôles automatiques", "valeurs aberrantes"), "Les relevés atypiques sont signalés pour vérification avant de rejoindre les résultats consolidés."),
)
METRIC_KEYS = (
    "participants", "activeParticipants30d", "messages", "messages30d",
    "stars", "likes", "contributors", "views30d",
)


def load_themes():
    themes = []
    for row in CORPUS.strip().splitlines():
        fields = row.split("|")
        themes.append(Theme(*fields[:6], tuple(fields[6].split(",")), tuple(fields[7].split(";"))))
    return themes


def seeded(seed, scope):
    return random.Random(f"{seed}/{scope}")


def theme_sizes(themes, seed):
    """Distribue 500 projets par plus forts restes, avec des densités inégales."""
    minimum = 5
    remaining = PROJECT_COUNT - minimum * len(themes)
    weights = {theme.id: seeded(seed, f"volume/{theme.id}").randint(1, 16) ** 2 for theme in themes}
    total = sum(weights.values())
    allocations = {key: divmod(remaining * weight, total) for key, weight in weights.items()}
    counts = {key: minimum + quotient for key, (quotient, _) in allocations.items()}
    by_remainder = sorted(allocations, key=lambda key: (-allocations[key][1], key))
    for key in by_remainder[:PROJECT_COUNT - sum(counts.values())]:
        counts[key] += 1
    return counts


def choose_slots(theme, count, seed):
    rng = seeded(seed, f"catalogue/{theme.id}")
    ranked = []
    for (class_id, weight) in zip(CLASSIFICATIONS, CLASS_SELECTION_WEIGHTS, strict=True):
        for site_index, _ in enumerate(theme.sites):
            ranked.append((rng.expovariate(weight), class_id, site_index))
    slots = [(class_id, site_index) for _, class_id, site_index in sorted(ranked)]
    if theme.id == "eaux-cotieres":
        # Référence fictive reprise de l’atlas expérimental.
        anchor = ("observatoire", 1)
        slots.remove(anchor)
        slots.insert(0, anchor)
    return sorted(slots[:count])


def build_activity(project_id, seed):
    rng = seeded(seed, f"activite/{project_id}")
    profile = rng.choices(("recent", "steady", "quiet", "dormant", "visible"), (12, 42, 18, 19, 9))[0]
    age_ranges = {"recent": (0, 60), "steady": (60, 1700), "quiet": (30, 1700),
                  "dormant": (120, 2100), "visible": (20, 2000)}
    age = rng.randint(*age_ranges[profile])
    age_factor = min(1.0, age / 220)
    participants = min(1930, 1 + round(rng.lognormvariate(2.5, 1.22) * (0.25 + 0.75 * age_factor)))
    discussion_rate = {"recent": 2.8, "steady": 5.0, "quiet": 0.7, "dormant": 3.9, "visible": 2.1}
    messages = round(participants * discussion_rate[profile] * rng.lognormvariate(0, 0.92) * age_factor)
    active_range = {"recent": (0.35, 1), "steady": (0.1, 0.7), "quiet": (0, 0.19),
                    "dormant": (0, 0), "visible": (0.06, 0.47)}
    active = round(participants * rng.uniform(*active_range[profile]))
    recent_messages = messages if age < 30 else min(messages, round(active * rng.lognormvariate(0.7, 0.9)))
    if recent_messages:
        active = max(active, 1)
    attention = (0.3 + math.sqrt(participants)) * rng.lognormvariate(0.2, 1.25)
    attention *= 8 if profile == "visible" else 1
    stars = round(attention * age_factor * rng.uniform(0.15, 2.8))
    likes = round(attention * age_factor * rng.lognormvariate(0.75, 0.8))
    contributors = min(participants, 1 + round(participants * rng.uniform(0.02, 0.45)))
    views = round((attention * rng.uniform(2, 20) + active) * (0.08 if profile == "dormant" else 1))
    created = SNAPSHOT - timedelta(days=age)
    last_age = rng.randint(31, age) if profile == "dormant" else rng.randint(0, min(age, 29))
    last_activity = SNAPSHOT - timedelta(days=min(last_age, 29) if recent_messages else last_age)
    values = (participants, active, messages, recent_messages, stars, likes, contributors, views)
    return created.isoformat(), last_activity.isoformat(), dict(zip(METRIC_KEYS, values, strict=True))


def build_projects(themes, seed):
    projects = []
    sizes = theme_sizes(themes, seed)
    for theme in themes:
        for class_id, site_index in choose_slots(theme, sizes[theme.id], seed):
            classification = CLASSIFICATIONS[class_id]
            site = theme.sites[site_index]
            anchor = (theme.id, class_id, site_index) == ("eaux-cotieres", "observatoire", 1)
            project_id = "oh-hydrophone-delta" if anchor else f"oh-{theme.id}-{class_id}-{site_index + 1:02d}"
            title = "Hydrophone Delta" if anchor else f"{theme.name} · {site} — {classification.title}"
            template = seeded(seed, f"redaction/{project_id}").choice(classification.descriptions)
            description = template.format(site=site, focus=theme.focus, sources=theme.sources, challenge=theme.challenge)
            focus_tags, focus_sentence = seeded(seed, f"angle/{project_id}").choice(FOCUSES)
            if anchor:
                description = (
                    "Dans l’estuaire de la Gironde, une petite équipe suit les sons sous-marins sur deux cycles de marée. "
                    "Elle aligne des extraits d’hydrophone sur les relevés de marée et annote les passages de bateaux "
                    "pour faciliter la lecture des sons biologiques."
                )
            created, last_activity, metrics = build_activity(project_id, seed)
            projects.append({
                "id": project_id,
                "title": title,
                "description": f"{description} {focus_sentence}",
                "categoryId": theme.category_id,
                "classificationId": class_id,
                "themeId": theme.id,
                "studyArea": site,
                "subjectTags": sorted(theme.subjects),
                "methodTags": sorted(classification.methods),
                "focusTags": sorted(focus_tags),
                "createdOn": created,
                "lastActivityOn": last_activity,
                "metrics": metrics,
            })
    return sorted(projects, key=lambda project: project["id"])


def semantic_vectors(projects):
    """Cosinus sur tags éditoriaux explicites, pondérés par fréquence inverse."""
    features = []
    for project in projects:
        tags = {f"sujet/{tag}": 1.0 for tag in project["subjectTags"]}
        tags.update({f"methode/{tag}": 0.55 for tag in project["methodTags"]})
        tags.update({f"angle/{tag}": 0.65 for tag in project["focusTags"]})
        features.append(tags)
    frequencies = Counter(feature for row in features for feature in row)
    vectors = []
    for row in features:
        vector = {key: value * (1 + math.log((1 + len(projects)) / (1 + frequencies[key])))
                  for key, value in row.items()}
        norm = math.sqrt(math.fsum(value ** 2 for value in vector.values()))
        vectors.append({key: value / norm for key, value in vector.items()})
    return vectors


def build_edges(projects):
    vectors = semantic_vectors(projects)
    subjects = [set(project["subjectTags"]) for project in projects]
    neighbors = defaultdict(list)
    for i, j in combinations(range(len(projects)), 2):
        shared_subjects = subjects[i] & subjects[j]
        if not shared_subjects:
            continue
        common_features = vectors[i].keys() & vectors[j].keys()
        weight = math.fsum(vectors[i][key] * vectors[j][key] for key in sorted(common_features))
        weight = round(min(weight, 1.0), 5)
        neighbors[i].append((weight, j))
        neighbors[j].append((weight, i))

    # La sélection ajoute des ponts éditoriaux en gardant exactement le même score.
    selected = {}
    for i, project in enumerate(projects):
        ranked = sorted(neighbors[i], key=lambda candidate: (-candidate[0], projects[candidate[1]]["id"]))
        local = ranked[:6]
        external = [(weight, j) for weight, j in ranked
                    if projects[j]["themeId"] != project["themeId"] and weight >= 0.095]
        # Un deuxième thème voisin est utile même lorsque plusieurs variantes du premier se ressemblent.
        seen_themes = {projects[j]["themeId"] for _, j in local}
        bridges = []
        for weight, j in external:
            theme_id = projects[j]["themeId"]
            if theme_id not in seen_themes:
                bridges.append((weight, j))
                seen_themes.add(theme_id)
            if len(bridges) == 2:
                break
        for weight, j in local + bridges:
            pair = tuple(sorted((project["id"], projects[j]["id"])))
            selected[pair] = weight
    return [{"source": source, "target": target, "weight": weight}
            for (source, target), weight in sorted(selected.items())]


def build_dataset(seed):
    themes = load_themes()
    projects = build_projects(themes, seed)
    return {
        "schemaVersion": "1.0.0",
        "datasetId": "oud-hive-atlas-synthetic-500",
        "metadata": {
            "synthetic": True,
            "language": "fr",
            "seed": seed,
            "snapshotOn": SNAPSHOT.isoformat(),
            "categoryDefinition": "Domaine traité par le projet.",
            "classificationDefinition": "Type de contribution ou de livrable, indépendant du domaine.",
            "themeDefinition": "Famille éditoriale de départ, utilisable pour filtrer ou comparer les communautés calculées.",
            "semanticSimilarity": {
                "method": "Cosinus de tags éditoriaux synthétiques pondérés par IDF, sur une échelle de 0 à 1.",
                "features": ["subjectTags", "methodTags", "focusTags"],
                "idf": "1 + ln((1 + nombre de projets) / (1 + fréquence du tag))",
                "featureWeightsBeforeL2Normalization": {"subjectTags": 1.0, "methodTags": 0.55, "focusTags": 0.65},
                "edgeSelection": "Six meilleurs voisins partageant au moins un sujet, puis jusqu’à deux voisins de thèmes supplémentaires avec un score >= 0,095. Union non orientée. Les égalités sont départagées par identifiant.",
                "textForEmbeddings": ["title", "description", "subjectTags", "methodTags", "focusTags"],
                "edgesDirected": False,
            },
            "metricDefinitions": dict(zip(METRIC_KEYS, (
                "Participants inscrits au projet depuis sa création.",
                "Participants distincts actifs dans les 30 derniers jours.",
                "Messages cumulés depuis la création du projet.",
                "Messages publiés dans les 30 derniers jours.",
                "Étoiles cumulées attribuées au projet.",
                "Mentions J’aime cumulées sur le projet et ses publications.",
                "Participants ayant contribué à un livrable au moins une fois.",
                "Vues du projet dans les 30 derniers jours, répétitions comprises.",
            ), strict=True)),
        },
        "categories": [{"id": key, "label": value} for key, value in CATEGORIES.items()],
        "classifications": [{"id": key, "label": value.label} for key, value in CLASSIFICATIONS.items()],
        "themes": [{"id": theme.id, "categoryId": theme.category_id,
                    "label": "Eaux côtières" if theme.id == "eaux-cotieres" else theme.name} for theme in themes],
        "projects": projects,
        "semanticEdges": build_edges(projects),
    }


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique_index(rows, name):
    lookup = {row["id"]: row for row in rows}
    require(len(lookup) == len(rows), f"Identifiants {name} en double")
    require(all(re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", key) for key in lookup),
            f"Identifiants {name} invalides")
    return lookup


def validate(data):
    categories = unique_index(data["categories"], "de catégories")
    classifications = unique_index(data["classifications"], "de classifications")
    themes = unique_index(data["themes"], "de thèmes")
    projects = unique_index(data["projects"], "de projets")
    require(len(projects) == PROJECT_COUNT, "Nombre de projets incorrect")
    require(not categories.keys() & classifications.keys(), "Taxonomies ambiguës")
    require(all(theme["categoryId"] in categories for theme in themes.values()), "Domaine de thème inconnu")
    require(len({row["title"] for row in projects.values()}) == PROJECT_COUNT, "Titres dupliqués")
    require(len({row["description"] for row in projects.values()}) == PROJECT_COUNT, "Descriptions dupliquées")
    require({row["categoryId"] for row in projects.values()} == categories.keys(), "Domaines incomplets")
    require({row["classificationId"] for row in projects.values()} == classifications.keys(), "Types incomplets")
    require({row["themeId"] for row in projects.values()} == themes.keys(), "Thèmes incomplets")
    require(list(projects) == sorted(projects), "Ordre des projets instable")
    snapshot = date.fromisoformat(data["metadata"]["snapshotOn"])
    for project_id, row in projects.items():
        require(row["categoryId"] == themes[row["themeId"]]["categoryId"], f"Famille mal classée {project_id}")
        require(len(row["description"].split()) >= 20, f"Description trop brève {project_id}")
        require(all(tags and sorted(set(tags)) == tags for tags in (row["subjectTags"], row["methodTags"], row["focusTags"])),
                f"Tags invalides {project_id}")
        metrics = row["metrics"]
        require(set(metrics) == set(METRIC_KEYS), f"Métriques manquantes {project_id}")
        require(all(type(value) is int and value >= 0 for value in metrics.values()), f"Compteurs invalides {project_id}")
        require(max(metrics["activeParticipants30d"], metrics["contributors"]) <= metrics["participants"],
                f"Comptage de participants incohérent {project_id}")
        require(metrics["messages30d"] <= metrics["messages"], f"Comptage de messages incohérent {project_id}")
        require(not metrics["messages30d"] or metrics["activeParticipants30d"] > 0,
                f"Messages récents sans membre actif {project_id}")
        created = date.fromisoformat(row["createdOn"])
        last_active = date.fromisoformat(row["lastActivityOn"])
        require(created <= last_active <= snapshot, f"Dates incohérentes {project_id}")
        require((last_active > snapshot - timedelta(days=30)) or
                not (metrics["messages30d"] or metrics["activeParticipants30d"]), f"Activité incohérente {project_id}")

    adjacency = defaultdict(set)
    last_pair = ("", "")
    between_categories = 0
    for edge in data["semanticEdges"]:
        source, target, weight = edge["source"], edge["target"], edge["weight"]
        require(source in projects and target in projects, f"Relation orpheline {(source, target)}")
        require(source < target and last_pair < (source, target), f"Relation double ou non canonique {(source, target)}")
        require(type(weight) in (float, int) and 0 < weight <= 1, f"Poids invalide {(source, target)}")
        require(set(projects[source]["subjectTags"]) & set(projects[target]["subjectTags"]),
                f"Relation sans sujet partagé {(source, target)}")
        last_pair = source, target
        adjacency[source].add(target)
        adjacency[target].add(source)
        between_categories += projects[source]["categoryId"] != projects[target]["categoryId"]

    remaining = set(projects)
    components = []
    while remaining:
        start = min(remaining)
        stack = [start]
        remaining.remove(start)
        size = 0
        while stack:
            size += 1
            for neighbor in adjacency[stack.pop()]:
                if neighbor in remaining:
                    remaining.remove(neighbor)
                    stack.append(neighbor)
        components.append(size)
    require(set(adjacency) == set(projects) and min(map(len, adjacency.values())) >= 6,
            "Projets sans assez de voisins")
    require(between_categories > 0, "Graphe sans ponts entre domaines")
    return {"projects": len(projects), "categories": len(categories), "classifications": len(classifications),
            "themes": len(themes), "edges": len(data["semanticEdges"]), "crossCategoryEdges": between_categories,
            "components": sorted(components, reverse=True),
            "degreeRange": [min(map(len, adjacency.values())), max(map(len, adjacency.values()))]}


def encode(data):
    return (json.dumps(data, ensure_ascii=False, allow_nan=False, indent=2) + "\n").encode("utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--seed", default=SEED, help="Graine du catalogue et de l’activité")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--output", type=Path, help="Chemin de sortie du JSON")
    mode.add_argument("--check", type=Path, help="Valide un JSON et compare sa régénération octet par octet")
    args = parser.parse_args()
    if args.check:
        payload = args.check.read_bytes()
        data = json.loads(payload)
        summary = validate(data)
        require(payload == encode(build_dataset(data["metadata"]["seed"])), "La régénération diffère du fichier")
    else:
        data = build_dataset(args.seed)
        summary = validate(data)
        payload = encode(data)
        output = args.output or Path(__file__).with_name("oud-hive-atlas-500-projets.json")
        output.write_bytes(payload)
    summary["sha256"] = hashlib.sha256(payload).hexdigest()
    print(json.dumps(summary, ensure_ascii=False))


if __name__ == "__main__":
    main()
