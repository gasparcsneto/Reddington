# Retomada da cadeia Studio 172-R a 226-R

A base preservada é `3c6f4ae13849765493997a15a0ad56a64dcf3e2e`, a ponta candidata é `3006f0381c4314ce42939c9476fc248f5867e358` e a consolidação examinada é `549a9f51f2c029eca56f2ca0e171d265f518657c`. Foram conferidos 55 commits consecutivos com pai único, de 172-R a 226-R. A consolidação tem 87 commits exclusivos desde a base comum e a cadeia tem 55. Os 55 têm algum arquivo tocado pelas duas linhas, incluindo documentação ou CI. Em 21 há sobreposição em `src/` ou `web/`. Nenhum patch está marcado como equivalente pelo Git. Equivalência funcional continua a exigir revisão do comportamento. [Inventário](evidence/studio-172r-226r-inventory.json) · [Handoff original](https://github.com/gasparcsneto/Reddington/pull/348#issuecomment-8170158163)

### Primeiro lote

A 172-R torna atômicos a admissão de replay parcial e o restauro dos passos já encerrados. O checkout consolidado ainda separa a admissão e a restauração. A simulação de merge identificou conflitos em `src/sqlite.rs` e `docs/PARITY_MATRIX.md`. A consolidação inclui o limite mensal de execuções da Fase 184 e a retenção de dados da Fase 180, que precisam ser preservados na transação reconciliada. A aceitação deve demonstrar rollback da admissão quando a restauração falha, nenhuma etapa reivindicável por worker independente nessa falha, respeito da cota mensal e preservação dos dados e permissões da execução original. [Fase 184](https://github.com/gasparcsneto/Reddington/pull/381) · [Evidência histórica 172-R](evidence/studio-ci-2404b69.json)

A 173-R usa a admissão anterior para persistir o vínculo e a recuperação do replay. As mudanças candidatas devem ser avaliadas antes de criar outro registro de replay. A janela de contexto da Fase 200 já contém o bloqueio de novos efeitos quando seus recibos são compactados. A cadeia 175–178 e 207–208 toca as ferramentas e o runtime dos agentes, de modo que a integração precisa preservar esse bloqueio e o smoke da resposta ambígua. Os recibos existentes de e-mail e a reconciliação de locação já são proteção persistente específica de domínio. Um futuro registro comum precisa estender essas garantias e conservar os mecanismos específicos do provedor. [Fase 200](https://github.com/gasparcsneto/Reddington/pull/396) · [Proteção operacional](../OPERATIONAL_PROTECTION.md)

Os PRs #375 e #376 são rascunhos da base anterior. A supervisão pede novos candidatos próprios em ordem de dependência. As CIs históricas 52418402024 e 52422784321 confirmam o evento push de 172-R e 226-R, respectivamente. A promoção usa push e pull request aprovados na árvore reconciliada e a leitura final das revisões. [PR #375](https://github.com/gasparcsneto/Reddington/pull/375) · [PR #376](https://github.com/gasparcsneto/Reddington/pull/376) · [Prova cumulativa histórica](evidence/studio-ci-3006f03.json)

### Continuidade complementar

O plano complementar reaproveita o ledger SQLite e seu grafo, a recuperação explícita de leases expirados e a classificação de CI. O comparador não reserva, altera ou promove tarefas. O exportador de handoff só admite o plano complementar correspondente ao digest do ledger. Inclui IDs, dependências, estados, contagem de tentativas e validade da reserva. Notas, hipóteses, dados da reserva e valores de credenciais ficam fora. Cada arquivo de entrada da CI é uma observação capturada do workflow e contém os eventos e SHAs observados. Nenhum progresso foi atribuído às 150 tarefas originais. [Plano complementar](studio-continuity-complement-plan.json)

```sh
python3 -B -m rades.studio_chain inventory \
  3c6f4ae13849765493997a15a0ad56a64dcf3e2e \
  549a9f51f2c029eca56f2ca0e171d265f518657c \
  3006f0381c4314ce42939c9476fc248f5867e358 172 226
python3 -B -m rades.studio_chain ci SHA WORKFLOW_ID RUNS.json
python3 -B -m rades.studio_chain handoff LEDGER.sqlite docs/rades/studio-continuity-complement-plan.json
```

Para cada evento, a evidência usa o run mais recente e a maior tentativa informada em `run_attempt`. Uma nova tentativa em andamento bloqueia a promoção mesmo se a anterior teve sucesso. Uma nova tentativa aprovada substitui um resultado anterior do mesmo run. Entradas antigas sem o campo são interpretadas como primeira tentativa. Ao reunir snapshots, preserve `run_attempt` da resposta REST do GitHub. Se dois snapshots da mesma tentativa discordarem, o estado `conflicting_snapshots` exige uma observação atual independente. Esta classificação é somente leitura. A decisão de reexecutar um job segue a autorização e o orçamento existentes.

### Instruções de handoff

Trabalhe em português, no Codex Cloud e no GitHub. Antes de editar, recupere os SHAs e a CI atuais, confira as três superfícies de revisão e confirme o ledger. Preserve a branch principal, os PRs dos demais agentes e o histórico da cadeia. A próxima promoção proposta é a 172-R, sujeita à reserva e à coordenação aceitas pelo preflight apropriado. Em checkout novo do SHA vigente, reaplique apenas o delta preservado, resolva os conflitos de admissão e matriz, cubra a cota mensal e a concorrência e rode a validação completa. Abra seu próprio PR em rascunho, use as duas CIs do SHA reconciliado e confira revisões imediatamente antes de um merge autorizado apenas na consolidação. Depois registre a árvore integrada e selecione a 173-R. Se a reserva estiver bloqueada, preserve os candidatos e avance nas tarefas independentes do plano complementar.

O checkpoint operacional validado está em 148/150. O Hermes depende de aprovação independente e disponibilização autorizada do bundle. O PostgreSQL exige os requisitos H1–H7 em hosts independentes. Referências de laboratório multi-container e provas sintéticas continuam como etapas intermediárias. [Checkpoint #160](https://github.com/gasparcsneto/Reddington/pull/160) · [Laboratório #164](https://github.com/gasparcsneto/Reddington/pull/164) · [Revisão Hermes #393](https://github.com/gasparcsneto/Reddington/pull/393)
