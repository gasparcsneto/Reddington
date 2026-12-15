# F1-MCP-WORKFLOW-STORE · Reserva durável em SQLite

A migração aditiva para o esquema SQLite 7 registra a versão do documento,
a proposta e as gerações de aprovação. Os eventos de aprovação e reserva
incluem a geração e o operador. O par run e nó identifica a proposta e,
com a geração, identifica o recibo. O escopo opaco do login e o nonce
do emissor ficam no banco. Nenhum dos dois vai para os eventos.

A publicação e a admissão v2 são operações do store destinadas ao
supervisor confiável. O store valida o documento contra o SHA-256 do
pacote fornecido pelo supervisor. O predecessor confirma o checkpoint,
abre a espera de aprovação e grava o evento em uma transação. A
aprovação usa a geração revisada e dura até dois minutos, limitada
pelos dez minutos da espera original. O scanner do worker avança
aprovações expiradas de volta à espera e esgota a espera em dead letter.
Cancelar o run fecha a autorização pelo estado do passo e mantém o
recibo para auditoria.

A reserva exige que a geração ativa ainda corresponda à proposta, ao
operador, ao login, ao emissor e ao pacote. SQLite consome o recibo,
atribui a lease de dez segundos e registra a reserva na mesma transação.
A lease especializada expira em `mcp_outcome_unknown`. O worker comum
continua a executar `manual` e `set`, inclusive num run v2, e suas
operações de claim, heartbeat e conclusão excluem o nó MCP. O resultado
precisa corresponder ao preview determinístico antes de liberar filhos.
A falha especializada usa códigos fixos e encerra o passo.

O servidor exige configuração de identidade se o banco contiver
revisões v2. Para migrar, pare servidores e workers antigos antes de
abrir a base com a nova versão. O backup continua aceitando esquemas
anteriores. As operações do store que recebem a identidade e o hash
pressupõem que o chamador autenticou o login e verificou o pacote. O
próximo lote liga essas operações ao supervisor com a barreira local de
revogação e uma cópia privada e imutável da fixture. As rotas de
publicação e execução e o Studio ainda usam v1.

## Evidência

| Critérios do contrato | Validação neste lote |
|---|---|
| MWF-01, MWF-02 | Migração preserva checkpoint v1. Admissão v2 separada, inicialização sem identidade recusada, proposta SHA-256 comparada a vetor independente com Unicode. Corrida de aprovação em duas conexões produz um vencedor. |
| MWF-03, MWF-04 | Corrida de reserva produz um vencedor. Identidade de login, operador, emissor e pacote divergentes bloqueiam o consumo. Worker comum não pode reservar nem renovar a lease MCP. Revogação de sessão real pertence ao próximo lote. |
| MWF-05, MWF-06 | Limites inclusivos de expiração, relógio anterior à aprovação, troca de geração e cancelamento antes e depois da reserva exercitados no banco. |
| MWF-07, MWF-08 | Falha injetada no INSERT do evento reverte a reserva inteira. Reabertura do banco recupera lease expirada em dead letter e bloqueia commit tardio. Resultado incorreto não libera filho. |
| MWF-09, MWF-10 | Reuso idempotente preserva proposta. Replay obtém novo vínculo. Backup exige novo emissor. Eventos não contêm argumentos nem identificadores internos de login. O subprocesso do workflow aguarda integração. |

Execute `cargo test --locked --test durable workflow_mcp::` para
reproduzir os seis ensaios em bancos temporários com relógio controlado.
A CI também valida as suites v1, o modelo de referência Python, a
formatação, o Clippy e os serviços locais da integração existente.
Não houve medição de tokens nem benchmark neste lote.
[Ensaios SQLite](../../tests/durable/mcp.rs) ·
[Contrato e critérios](mcp-workflow-spec.md)

## Retomada

`F1-MCP-WORKFLOW-DISPATCH` integra exclusivamente a fixture local fixada.
A aceitação exige prova de revogação antes da reserva, cancelamento após
reserva, validação de proveniência, limite de concorrência e falha segura
quando o sandbox estiver indisponível. A ativação no Studio depende da
validação do dispatcher.
