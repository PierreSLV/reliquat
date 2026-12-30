#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Render the applet without a compositor or access to account data."""
import argparse
import base64
import html
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
BASE = ROOT / "crates/applet/tests/visual"
OUTPUT = ROOT / "target/visual"
LABELS = {
    "105-integrations-open": "Intégrations dépliées et LM Studio dans l’IA locale",
    "106-arrange": "Modifier l’accueil", "107-arrange-keyboard": "Déplacement au clavier",
    "109-folded-long-limit": "Limite au nom très long repliée",
    "110-lm-studio-stopped": "LM Studio arrêté",
    "111-health-integrations": "Diagnostic avec toutes les sources",
    "112-local-clients": "IA locale repliée, Ollama et LM Studio",
    "108-arrange-drag": "Glisser une source",
    "panel-copilot": "Panneau suivant Copilot", "panel-openrouter": "Panneau suivant OpenRouter",
    "panel-no-text": "Panneau sans texte", "panel-bars": "Panneau, barres seules",
    "panel-session": "Panneau, session seule", "panel-week": "Panneau, semaine seule",
    "panel-lm-studio": "Panneau suivant LM Studio",
    "75-home-normal": "Accueil avec deux abonnements",
    "76-home-old": "Limites anciennes et expirées",
    "77-home-unread": "Outils détectés sans relevé de quota",
    "78-home-week-only": "Abonnement avec une limite hebdomadaire seule",
    "79-home-fast-pace": "Risque d’épuisement sur l’accueil",
    "80-local-collapsed": "IA locale repliée",
    "81-local-auto": "IA locale dépliée automatiquement",
    "82-home-integrations": "Les quatre intégrations sur l’accueil",
    "83-history-off-tokens": "Tokens récents avec l’historique désactivé",
    "84-advanced-sources": "Serveur Ollama distant en erreur",
    "86-advanced-alerts": "Options avancées des alertes",
    "87-advanced-diagnostics": "Options avancées du diagnostic",
    "88-local-action-error": "Échec d’une action Ollama, serveur joignable",
    "89-stale-claude-details": "Actualiser un relevé Claude ancien",
    "90-stale-chatgpt-cli-on": "Actualiser un relevé ChatGPT ancien avec la CLI activée",
    "91-stale-chatgpt-cli-off": "Actualiser un relevé ChatGPT ancien avec la CLI désactivée",
    "92-orange-thresholds": "Seuils normal, avertissement et critique avec un accent orange",
    "93-hover-tab": "Survol d’un onglet inactif",
    "94-focus-tab": "Focus clavier d’un onglet inactif",
    "95-hover-subscription": "Survol d’un abonnement",
    "96-focus-subscription": "Focus clavier d’un abonnement",
    "97-hover-local": "Survol de l’IA locale",
    "98-focus-local": "Focus clavier de l’IA locale",
    "99-hover-integration": "Survol d’une intégration",
    "100-focus-integration": "Focus clavier d’une intégration",
    "101-hover-model": "Survol d’un modèle Ollama",
    "102-focus-model": "Focus clavier d’un modèle Ollama",
    "103-hover-link": "Survol d’un lien",
    "104-focus-link": "Focus clavier d’un lien",
    "71-integration-error": "Dernier relevé avec erreur d’intégration",
    "72-lm-studio-offline": "Dernier relevé de LM Studio arrêté",
    "73-integration-only-display": "Indicateur avec Copilot seul",
    "74-integration-only-alerts": "Périmètre des alertes avec Copilot seul",
    "70-discovery": "Détection locale des fournisseurs",
    "66-integrations-home": "Quotas et sources sur l’accueil", "67-antigravity-groups": "Groupes Antigravity",
    "68-lm-studio": "Inventaire LM Studio", "69-openrouter-budget": "Budget OpenRouter",
    "62-remote-home": "Serveur Ollama dans l’accueil", "63-remote-details": "Modèles du serveur",
    "64-remote-settings": "Configuration du serveur", "65-remote-offline": "Serveur injoignable",
    "57-sensors":"Sondes GPU", "58-running":"Placement et durée", "59-inspect":"Fiche en lecture seule",
    "60-context":"Estimation du cache", "61-fit":"Contexte réduit",
    "55-guidance": "Risque et épuisement estimé", "56-forecast": "Alerte prédictive activée",
    "48-export": "Exporter les mesures", "49-export-saved": "Fichier enregistré",
    "53-forget-names": "Suppression des noms seuls", "54-export-named": "Export d’un modèle précis",
    "52-shared-age": "Deux quotas avec un relevé ancien commun",
    "50-export-full": "Disque plein", "51-export-local": "Export des ressources locales",
    "44-online-home": "Abonnements Claude et ChatGPT",
    "45-codex-home": "ChatGPT seul", "46-ollama-home": "Ollama seul", "47-empty-home": "Accueil vide",
    "33-start": "Historique désactivé", "34-history": "Quotas et rythme",
    "35-tokens": "Tokens et modèles", "36-history-settings": "Confidentialité et rétention",
    "37-empty-history": "En attente de mesures", "38-history-error": "Base indisponible",
    "39-history-model": "Modèle sélectionné", "42-local-private": "IA locale sans noms de modèles", "41-local-history": "VRAM et modèles Ollama", "40-history-erase": "Confirmation de suppression",
    "32-health-gpu": "Modèles et identifiants GPU",
    "31-health-codex": "Relevé et abonnement ChatGPT",
    "25-loaded-critical": "Deux alertes et un modèle actif", "26-ollama-focused": "Ollama seul, quotas masqués",
    "27-partial": "Données partielles", "28-refresh": "Actualisation locale",
    "29-preview": "Aperçu du panneau", "30-confirm": "Confirmation au clavier",
    "23-gpu": "Détails mémoire", "24-mixed": "Deux comptes actifs",
    "01-main": "Vue d’ensemble", "02-settings": "Préférences",
    "05-alerts": "Alertes désactivées", "06-health": "État des sources",
    "07-health-claude": "Diagnostic Claude", "08-sources-bottom": "Options avancées des préférences",
    "09-alerts-on": "Alertes par quota", "10-alerts-bottom": "Règles par quota",
    "11-inventory": "Modèles disponibles", "12-tokens": "Tokens par modèle",
    "13-critical": "Seuil critique", "14-remaining": "Quota restant",
    "15-local": "IA locale", "16-read-only": "Lecture seule",
    "17-offline": "Sources indisponibles", "18-empty": "Collecte suspendue",
    "19-invalid": "Configuration invalide", "20-fractional": "Échelle 125 %",
    "21-monthly": "Quota mensuel seul", "22-stale-week": "Relevé hebdomadaire ancien",
    "panel-horizontal": "Panneau horizontal", "panel-vertical": "Panneau vertical",
}


def render(dest):
    build = subprocess.run(
        ["cargo", "test", "--locked", "-p", "reliquat", "--no-run",
         "--message-format=json-render-diagnostics"], cwd=ROOT, check=True,
        stdout=subprocess.PIPE, text=True)
    (exe,) = (m["executable"] for m in map(json.loads, build.stdout.splitlines())
              if m.get("executable") and m["profile"]["test"]
              and m["target"]["name"] == "reliquat")
    with tempfile.TemporaryDirectory() as home:
        for lang in ("fr", "en"):
            env = dict(PATH=os.environ["PATH"], HOME=home, TZ="UTC", LANG="C.UTF-8",
                       COSMIC_VISUAL_LANG=lang, COSMIC_VISUAL_OUT=str(dest))
            subprocess.run([exe, "--ignored", "--exact", "app::visual_tests::popup_gallery"],
                           cwd=home, env=env, check=True)
    expected = {f"{lang}-{theme}/{case}.png" for lang in ("fr","en")
                for theme in ("light","dark") for case in LABELS}
    files = {f.relative_to(dest).as_posix() for f in dest.glob("*/*.png")}
    if expected != files:
        raise SystemExit(f"Scénarios manquants ou inattendus {expected ^ files}")
    return files


def picture(path, caption):
    if not path.is_file():
        return "<p>Capture absente</p>"
    uri = base64.b64encode(path.read_bytes()).decode()
    return f'<figure><figcaption>{caption}</figcaption><img alt="{caption}" src="data:image/png;base64,{uri}"></figure>'


def report(dest, files, changed):
    parts = []
    for key in sorted(files):
        group, name = key.split("/")
        label = html.escape(LABELS.get(Path(name).stem, name)) + " · " + html.escape(group)
        flag = key in changed
        body = picture(BASE / key, "Référence") if flag else ""
        body += picture(dest / key, "Rendu actuel" if flag else "Conforme")
        parts.append(f'<article data-group="{html.escape(group)}" data-changed="{int(flag)}">'
                     f'<h2>{label}</h2><section>{body}</section></article>')
    template = (ROOT / "scripts/visual.html").read_text()
    summary = f"{len(changed)} écart" + ("" if len(changed) == 1 else "s")
    page = template.replace("@COUNT@", str(len(files))).replace("@CHANGED@", summary)
    (dest / "index.html").write_text(page.replace("@CARDS@", "\n".join(parts)))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--accept", action="store_true", help="Replace reviewed reference images")
    args = parser.parse_args()
    OUTPUT.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=OUTPUT) as tmp:
        dest = Path(tmp)
        files = render(dest)
        previous = {f.relative_to(BASE).as_posix() for f in BASE.glob("*/*.png")}
        changed = (files ^ previous) | {k for k in files & previous
                                        if (dest / k).read_bytes() != (BASE / k).read_bytes()}
        if args.accept:
            if previous - files:
                raise SystemExit("Vérifier les références obsolètes avant de les retirer.")
            if any(not (OUTPUT / k).is_file()
                                or (OUTPUT / k).read_bytes() != (dest / k).read_bytes()
                                for k in files):
                raise SystemExit("Rendu différent du dernier rapport. Relancer just visual.")
            for key in sorted(files):
                (BASE / key).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(dest / key, BASE / key)
            changed.clear()
        report(dest, files | previous, changed)
        for key in sorted(files | {"index.html"}):
            (OUTPUT / key).parent.mkdir(parents=True, exist_ok=True)
            (dest / key).replace(OUTPUT / key)
    print(f"{len(files)} captures, écarts détectés = {len(changed)}. {OUTPUT / 'index.html'}")
    if changed:
        raise SystemExit("\n".join(sorted(changed)))


if __name__ == "__main__":
    main()
