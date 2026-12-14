# Preflight · 2026-12-14 UTC

| Verificação | Resultado |
|---|---|
| Checkout inicial | `/workspace` sem repositório utilizável. Clonado em diretório novo `/workspace/Reddington`. |
| PR #1 | Aberto, em rascunho, sem merge, de `docs/phase-0-audit` para `main`. |
| Revisão inicial | HEAD local e remoto do PR `746f39faba2e4d8cf3635d787012d9accffc4b4c`. Base do PR `482b9758412aa69b144ed113d7162fce90e5cd86`. Árvore de trabalho limpa. |
| Inspeção integral | Quatro arquivos versionados, lidos integralmente antes de editar. O diff do PR acrescentava AGENTS.md, ROADMAP.md e audit/phase-0.md ao README inicial. |
| Permissões | Conector GitHub reportou leitura e push. Confirmar a atualização por leitura do SHA remoto. A política permite escrita em /workspace e /tmp. |
| Rede | HTTPS no sandbox retornou falha de conexão ao proxy. Consulta somente leitura fora do sandbox retornou HTTP 200 via fluxo de aprovação. Clone concluído pelo mesmo fluxo. Conector GitHub confirmou estado do PR. |
| Ferramentas e recursos | Git, gh, curl, Python e Node disponíveis. Python expõe SQLite 3.53.1. Cinco CPUs visíveis e aproximadamente 30 GiB livres no filesystem consultado. Cargo e CLI sqlite3 ausentes do PATH. |
| Paralelismo | Ferramentas nativas de colaboração acionaram dois pesquisadores com identidades distintas após o preflight. Operações independentes de I/O também puderam ser iniciadas em paralelo. |
| Continuidade | Ferramenta de objetivo de thread presente, com criação reservada a solicitação explícita de objetivo nativo. Retomada operacional do RADES usa checkout e estado SQLite. Nenhuma garantia de execução contínua entre sessões foi verificada. |
| CI inicial | A árvore inicial não contém workflows de CI ou código executável. |

O clone público usa a URL indicada na diretiva. Pesquisa em snapshots públicos fica em /tmp, fora da árvore Reddington. As alterações do PR ficam restritas à branch de desenvolvimento. [PR #1](https://github.com/gasparcsneto/Reddington/pull/1)
