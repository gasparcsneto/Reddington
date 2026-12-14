# Inventário de fontes

Consulta em 2026-12-14 UTC. Fixação pelas releases estáveis devolvidas pelo endpoint oficial `releases/latest`, com resolução da tag para commit pela API GitHub.

| ID | Referência | Publicação da release UTC | Data de commit UTC | SHA de commit |
|---|---|---|---|---|
| N-SRC | n8n@3.5.6 | 2026-12-10 08:42:07 | 2026-12-10 07:57:45 | `e0804bab8702a0a0313b632e4180f3a3cfff4226` |
| H-SRC | Hermes v1.0.3 | 2026-12-12 20:35:40 | 2026-12-12 19:24:07 | `0d1146454c1f98757ec420f14ab480c29dc8367e` |

- **N-SRC.** Snapshot público do commit, SHA-256 do tarball `a6c4d3aa5eae1d1583346a6336499897e4f0ae9c0f20266af0dd69a26667e11b`. Versão do manifesto raiz 3.5.6. Pacotes têm versões próprias. [Release](https://github.com/n8n-io/n8n/releases/tag/n8n%403.5.6) · [Commit](https://github.com/n8n-io/n8n/tree/e0804bab8702a0a0313b632e4180f3a3cfff4226)
- **H-SRC.** Snapshot público do commit, SHA-256 do tarball `af15062fb9c3293e88c627da76b5e621ded98c222b14d462450c0246f9f1eb13`. O manifesto do checkout usa a versão de fallback 0.0.0. A identidade auditada vem da tag resolvida. [Release](https://github.com/NousResearch/hermes-agent/releases/tag/v1.0.3) · [Commit](https://github.com/NousResearch/hermes-agent/tree/0d1146454c1f98757ec420f14ab480c29dc8367e)
- **N-DOC.** Índice retornou dez submapas com 1.444 entradas somadas antes de deduplicação. Amostra consultada inclui licenciamento, filas, runners, aprovação em ferramentas, modos de execução e ambientes. Páginas publicadas são móveis. [Índice](https://docs.n8n.io/sitemap.xml) · [Licença](https://docs.n8n.io/n8n-community-license/community-license/license-faq) · [Filas](https://docs.n8n.io/deploy/host-n8n/configure-n8n/scaling/enable-queue-mode) · [Aprovação](https://docs.n8n.io/build/integrate-ai/ai-examples/human-in-the-loop-for-tools)
- **H-DOC.** Índice retornou 882 entradas antes de deduplicação. O site oficial foi usado para navegação e os documentos versionados em `apps/docs/content/en` para fixar incertezas relevantes. [Documentação oficial](https://hermes-agent.nousresearch.com/docs/) · [Documentação no commit](https://github.com/NousResearch/hermes-agent/tree/0d1146454c1f98757ec420f14ab480c29dc8367e/apps/docs/content/en)
- **R-PR.** Baseline do PR e árvore inicial. [Preflight](preflight.md) · [PR #1](https://github.com/gasparcsneto/Reddington/pull/1)

Os tarballs foram extraídos fora do repositório. O SHA-256 identifica o conteúdo recebido nesta sessão. A identidade da revisão vem do commit resolvido no GitHub. A matriz contém links por requisito e liga cada achado ao pin correspondente.
