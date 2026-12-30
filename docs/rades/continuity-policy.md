# Continuidade do RADES

1. Confira o [estado público](phase-0-state.json), o HEAD do PR e o plano. Abra um checkout da branch de desenvolvimento e revise qualquer divergência.
2. Abra o ledger local com `python3 -m rades.ledger status`. Em ambiente novo, inicialize com `python3 -m rades.ledger init docs/rades/phase-0-plan.json`. Reateste entregas públicas na ordem do plano, criando claims e referenciando evidências já validadas. A inicialização idempotente verifica o hash do plano.
3. Use `start "hipótese ou abordagem de trabalho" --seconds 3600` para obter o claim da próxima tarefa. Mantenha o token local. Ao assumir, verifique autorização, orçamento, executor e condição de parada.
4. Durante o trabalho, mantenha checkpoint de entrada, versões, hashes, saída parcial, condições de retry e ação restante. Registre a referência com `checkpoint ID REFERENCIA --lease TOKEN`.
   Durante uma espera autorizada, `--renew-seconds` estende a reserva vigente sem iniciar outra tentativa. O prazo continua limitado a 24 horas desde a emissão do lease.
   Para liberar o slot, use `checkpoint ID REFERENCIA --lease TOKEN --defer-seconds 300` com o lease vigente e uma referência sanitizada que identifique o SHA e a validação pendente. O ledger invalida o token anterior e permite reservar uma tarefa independente. As dependentes continuam aguardando.
   A partir de `resume_after`, `start` pode selecionar a mesma tarefa, retornar a referência em `resume_from` e emitir um novo lease na mesma tentativa. O adiamento aceita de 1 a 86400 segundos e não pode ser combinado com a renovação. A retomada depende de um executor autorizado. A promoção continua exigindo a CI do SHA exato.
5. Rode o critério de aceite da tarefa. Registre `done ID EVIDENCIA --lease TOKEN` após validação, ou `fail ID CHECKPOINT --failure CLASSE --lease TOKEN` com causa e ajuste.
6. Consulte `status` para selecionar a próxima. Ao encerrar, atualize o checkpoint público com IDs, evidências e maturidade. Valide revisão e critérios no PR antes de qualquer gate.

Os comandos usam `python3 -m rades.ledger` como prefixo. Um ledger local por revisão de plano conserva histórico do anterior quando houver mudança. Use `--db` antes do subcomando para escolher outro arquivo. O status omite tokens e hashes de lease, mas imprime referências e notas armazenadas. Mantenha apenas texto sanitizado nesses campos e revise-o antes de publicar. O processo não executa comandos derivados do plano ou do conteúdo das evidências.

Próxima sessão com acesso ao checkout e ferramentas pode retomar o arquivo público e o plano. A publicação de release, a licença definitiva e o início do produto requerem o aceite humano aplicável.

O plano sucessor da Continuidade 004 usa `python3 -m rades.ledger --db .rades/continuity-004.sqlite status`. Em ambiente novo, inicialize esse banco com `docs/rades/continuity-004-plan.json` e reateste somente as entregas do checkpoint e do CI. Preserve o banco da Fase 0 e sua trilha histórica. [Plano sucessor](continuity-004-plan.json)

O checkpoint de [Fase 1](phase-1-state.json) vincula a qualificação da Fase 0 ao próximo incremento operacional. O estado de CI do candidato de implementação deve ser conferido pelo SHA de HEAD do PR antes de reatestar as evidências de execução.

A Continuidade 005 usa `python3 -m rades.ledger --db .rades/continuity-005.sqlite status`.
Em outro ambiente, inicialize com `docs/rades/continuity-005-plan.json`.
Confira a base, o HEAD do PR empilhado e as evidências do [checkpoint](continuity-005-state.json).
Reateste os marcos usando os testes e artefatos registrados. Consulte a CI
pelo SHA exato do checkout para confirmar o último marco. Prossiga usando
a próxima ação do checkpoint quando concluir a validação.

Na Continuidade 006, `python3 -m rades.handoff --pr N` valida o SHA e a CI
antes de mostrar a próxima tarefa. Uma execução autorizada usa `--claim`
para obter um recibo único no GitHub e um lease privado no ledger. Em uma
falha ambígua, confira o recibo e o PR antes de preparar um lote de recuperação.
[Limites e evidências](../phase-1/continuity-006.md)

Um impedimento em `environment_blockers` remete a uma evidência local
e à condição de nova verificação. O handoff registra a tarefa como bloqueada
no ledger e seleciona uma independente. Ao qualificar um executor novo,
registre o preflight, revise o plano e o checkpoint e inicialize um ledger
sucessor. Preserve o registro do bloqueio anterior.

A Continuidade 062 mantém a espera de CI entre sessões. Use
`python3 -m rades.handoff --pr N --wait-ci 300` para observar o SHA
do checkout e `--claim` ao reservar a próxima tarefa autorizada.
[Operação, limites e recuperação](ci-continuity.md)
