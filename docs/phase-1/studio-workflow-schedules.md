# Agendas de workflows no Studio

O painel **Workflow schedules** está disponível no editor para
operadores autenticados. **New schedule** abre uma agenda pausada
com a identidade e a revisão publicadas do workflow aberto como
sugestão editável. O operador identifica a publicação exata,
configura o horário UTC e escolhe um disparo único ou um intervalo
fixo. Horário, intervalo e tolerância preservam milissegundos.

A agenda mostra a revisão da configuração, a publicação fixada e
a próxima ocorrência, quando houver. O operador pode editar uma
agenda pausada. Habilitação e revogação da publicação requerem
revisão explícita do vínculo. A revogação é permanente para o
agendamento daquela publicação e preserva a admissão manual.
O supervisor do servidor continua exigindo ativação explícita por
`REDDINGTON_WORKFLOW_SCHEDULER=local`.
[API autenticada](workflow-schedule-api.md) ·
[Ativação do supervisor](workflow-schedule-runtime.md)

A lista e o histórico apresentam até dez itens por página. As
decisões mostram a janela UTC, a revisão da agenda, as contagens e
o ID da execução quando houve admissão. **Refresh decisions**
atualiza a página enquanto preserva a revisão original de um
formulário em edição. Se outro operador tiver alterado a agenda,
o Studio recarrega a configuração e exige nova revisão antes de
reenviar. Ao sair, o Studio cancela as leituras e limpa o painel.

O teste usa Chromium em 1440 × 900 e 390 × 844, com timezone de
São Paulo. Ele verifica navegação por teclado, UTC, publicação
fixada, concorrência, habilitação, pausa, revogação, paginação,
limpeza de uma leitura atrasada após logout e largura do layout.
As mutações usam a API e o SQLite reais. A paginação do histórico
usa 11 decisões inseridas como fixture. A geração dessas decisões
pelo runtime foi verificada nos incrementos anteriores.
[Teste de navegador](../../tests/studio_workflow_schedules_smoke.py) ·
[Evidência](evidence/studio-workflow-schedules.json) ·
[Checkpoint](../rades/studio-workflow-schedules-state.json)
