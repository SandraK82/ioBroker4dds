# Projektbericht / Project report

Zweisprachiger Bericht zur Portierung von ioBroker auf zeroDDS.
Bilingual report on porting ioBroker onto zeroDDS.

| Sprache | Quelle | PDF |
|---------|--------|-----|
| Deutsch  | `dds4iobroker-report-de.tex` | `dds4iobroker-report-de.pdf` |
| English  | `dds4iobroker-report-en.tex` | `dds4iobroker-report-en.pdf` |

## Bauen / Build

```sh
latexmk -pdf dds4iobroker-report-de.tex
latexmk -pdf dds4iobroker-report-en.tex
# oder / or: tectonic dds4iobroker-report-de.tex
```

Inhaltliche Grundlage / content basis: die Git-Tags des Projekts
(`git tag | grep -E 'phase|report|^m0'`).
