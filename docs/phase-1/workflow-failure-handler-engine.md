# Motor de tratamento de falhas

O SQLite v32 registra vínculos por revisão, auditoria de geração
e entregas por run de origem. O método de configuração Rust exige
um operador e compara a geração esperada. A configuração aceita
duas publicações puras de workflows distintos, sem chamadas de
subworkflows. Atualizar ou revogar um vínculo desarma suas entregas
pendentes na transação da configuração.
[Contrato e limites](workflow-failure-handler-contract.md)

A fila reserva um lugar ao admitir uma origem manual integral vinculada.
Sucesso ou cancelamento libera o lugar. A transição a `dead_letter`
grava o envelope sanitizado e a entrega na mesma transação. A
falha transitória conserva a reserva até a resolução das tentativas.

O worker existente consulta até 32 entregas elegíveis por passagem.
Ele revalida o vínculo vigente no momento da admissão. Se a fila estiver
cheia, a entrega recebe um novo prazo e permanece persistida. Uma
entrega pendente expira depois de 24 horas. O reinício do worker
conserva o prazo e a geração.

O run criado recebe somente o envelope e a publicação fixada do
handler. A relação com a origem aparece no armazenamento e nos
detalhes do run. Uma mesma origem admite um handler automático
no máximo uma vez. O worker aplica os leases e a política de tentativas
do motor ao handler. A fronteira bloqueia replay direto e associação
de efeito externo a runs de tratamento. Os dois runs vinculados têm
proteção contra compactação.

A configuração foi validada pela interface Rust do armazenamento.
A API de operador expõe a configuração e a auditoria do vínculo.
[API de operador](workflow-failure-handler-api.md) ·
[Evidência](evidence/workflow-failure-handler-engine.json) ·
[Matriz](../../audit/feature-parity/matrix.csv)
