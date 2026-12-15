# Espera temporizada no Studio

O editor oferece o nó **Timed wait**. O operador configura uma duração
inteira entre 1 e 86.400.000 milissegundos e conecta o nó pela porta
`main`. Ramos de condições mantêm as portas `true` e `false`. Ao
adicionar a primeira espera, o próximo salvamento publica uma revisão
IR v4. Em um workflow IR v1, as arestas existentes recebem a porta de
origem `main`. A publicação anterior permanece acessível pelo seu
número. A edição fica disponível nos navegadores que preservam tokens
numéricos de JSON. Nos demais, a interface indica o uso da API.
[Contrato e API](workflow-wait-engine.md) · [Editor](../../web/editor.js)

Durante a execução, o painel lista os passos `sleeping` e seus prazos
UTC com milissegundos. Os eventos de armamento e vencimento mostram o
mesmo prazo. O resultado conserva o estado do timer, inclusive após
cancelamento ou retomada. O replay no histórico usa a revisão original
e calcula outro prazo no armamento. O painel lê o estado confirmado
pelo servidor, com atualização pelo stream autenticado.
[Teste de aceitação](../../tests/studio_workflow_wait_smoke.py)

A execução local em Chromium 156.0.8078.79 exercitou teclado, portas,
duração inválida, edição, execução, replay e cancelamento em 1440 × 900
e 390 × 844. O teste também verificou a revisão anterior após migrar
de IR v1, os bytes numéricos enviados e a recusa de edição em navegador
sem preservação numérica. A CI regular cobre a sintaxe do Studio, o
motor e os casos de processo via HTTP. A qualificação visual fica no
teste Chromium executado localmente.
[Evidência](evidence/studio-workflow-wait.json) ·
[Checkpoint](../rades/studio-workflow-wait-state.json)

A espera disponível usa admissão manual e duração relativa. N8-019
continua a registrar evidência estática dos modos upstream. Agenda,
webhook, callback e formulário seguem seus contratos próprios.
