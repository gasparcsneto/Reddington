# Contrato reutilizável de execução durável

Seis cenários existentes passaram a exercitar `WorkflowStore`,
`ExecutionQueue` e `ExecutionEvents` por uma fábrica de conexões. Cada
cenário abre conexões independentes para a mesma fixture isolada. Os
entrypoints SQLite conservam os nomes com que aparecem na CI.

| Cenário | Invariante verificado |
| --- | --- |
| Reabertura | Revisão e checkpoint persistem. O cursor devolve a cauda exata de uma sequência crescente por run. |
| Heartbeat | O lease vigente é renovado. Titular incorreto e epoch vencido recebem `StaleLease`. |
| Disputa de claim | Apenas uma conexão assume a mesma etapa pronta. |
| Falha transitória | As tentativas respeitam o atraso e terminam em dead letter. |
| Backpressure | A fila cheia devolve o recibo da chave conhecida. O mesmo pedido com `1` em lugar de `1.0` conflita. |
| Cancelamento e replay | A conclusão tardia é recusada e o replay usa a publicação original. |

O sétimo cenário disputa cancelamento e conclusão com duas conexões.
Somente um evento terminal é gravado. O cenário MCP força erro se houver
inserção de run antes da verificação de admissão pura. O caso de rollback
por falha de evento compara todas as saídas, estados e eventos com o
snapshot anterior.

## Relógio sob lock

O SQLite já adquiria `BEGIN IMMEDIATE` antes de ler o relógio na
conclusão bem-sucedida. A trait agora exige que os adaptadores implementem
as variantes de conclusão, renovação e falha com o relógio da autoridade
sob lock. O worker entrega o relógio também ao registrar uma falha.
Os métodos com instante fixo continuam disponíveis para fixtures que
controlam o relógio. O teste SQLite segura o writer lock até o callback
de contenção e então avança o relógio ao instante da expiração. As três
operações retornam `StaleLease` e preservam prazo, estado, saída e eventos.
[Aceitação da supervisão](https://github.com/gasparcsneto/Reddington/pull/148#issuecomment-7760344233)

O SQLite é a implementação exercitada neste incremento. O próximo
incremento avalia drivers e a compatibilidade com o contrato antes de
introduzir uma dependência de produção.
[ADR 0032](../decisions/0032-optional-postgres-queue-adapter.md) ·
[Evidência](evidence/distributed-queue-port-contract-tests.json) ·
[Checkpoint](../rades/distributed-queue-port-contract-tests-state.json)
