# Contrato da fila distribuída opcional

SQLite permanece a implementação local de referência. O ensaio compara
uma fila transacional em PostgreSQL com o mesmo contrato de execução. O
primeiro cenário usa nós puros, duas instâncias de worker e um serviço
coordenador local. A configuração fica isolada e os destinos de efeito
são fixtures. Redis Streams e JetStream continuam alternativas para um
ensaio separado. [ADR 0003](../decisions/0003-execution-queue-comparison.md)

## Fronteiras

- Preservar `WorkflowStore`, `ExecutionQueue` e `ExecutionEvents` como
  fronteiras do runtime. O coordenador resolve revisão, autorização e
  configuração de fila. O editor segue usando IDs e estados de execução
  existentes. O protocolo remoto é um adaptador dos mesmos comandos.
- O servidor de coordenação é a autoridade de horário e persistência.
  Cada worker se autentica com identidade própria, sem acesso direto ao
  banco. O servidor associa a credencial à identidade do worker e valida
  o vínculo com o claim em renovação, conclusão, falha e inspeção.
  Credenciais, corpo e segredos de ferramentas não entram no estado do
  lease. O ensaio usa um canal local autorizado. A implantação multi-host
  exige a política de transporte e identidade da [arquitetura de segurança](../architecture/README.md).
- O escopo do operador continua sendo aplicado antes de submissão, leitura,
  replay e cancelamento. Uma autorização local para executar um nó puro
  não concede acesso a um perfil ou a uma ferramenta com efeitos externos.
  Os gates MCP e Hermes continuam na fronteira atual.

## Persistência e protocolo

| Operação | Regra transacional |
| --- | --- |
| Admitir | Resolver revisão e entrada e aplicar limites antes de confirmar. Guardar o run, plano de execução e evento inicial na mesma transação. Uma chave idempotente conhecida recupera seu recibo, inclusive sob saturação. Mudança de revisão, entrada ou alvo produz conflito. |
| Conceder lease | Escolher candidatos por prontidão, run e nó. Pular uma linha já bloqueada evita esperar por outro processo. Revalidar o run e a prontidão do nó sob lock. Incrementar epoch e tentativa, fixar worker e prazo, e confirmar o claim com seu evento. |
| Renovar ou resolver | Adquirir locks na mesma ordem para todos os comandos. Ler o relógio da autoridade depois do lock e validar `(run, nó, worker, epoch, prazo)`. Commitar evento, estado e saída do nó antes de liberar dependentes. |
| Recuperar | Reexaminar leases vencidos em lotes limitados. Se houver orçamento, voltar à fila com elegibilidade calculada pelo servidor. Esgotamento produz estado terminal com causa sanitizada. Um efeito externo com resultado ambíguo exige reconciliação. |
| Cancelar | Impedir novos claims e invalidar o lease vigente antes de confirmar. Retornos tardios preservam o estado cancelado. |
| Ler eventos | Consultar com cursor por run após commit. Concorrência entre escritores não pode criar lacunas observáveis em um run. Um relay opcional pode redespachar por chave de evento sem autorizar uma segunda execução. |
| Replay | Criar um novo run a partir da revisão, recorte e entradas fixadas, conforme escopo atual do operador. O primeiro ensaio usa apenas nós puros e mantém os caminhos de efeito protegidos. |

Em PostgreSQL, `SKIP LOCKED` é apropriado para disputar trabalho. O contrato
prevê locks curtos de run e, em seguida, de nó em toda mutação. Uma linha
ocupada pode alterar a ordem de concessão entre workers; medir tempo de
fila e regressões de inanição sob carga. Validar a expiração após a espera
pelo lock com `clock_timestamp()`. Uma sequência global não determina a
ordem de confirmação. O contador ou outro cursor monotônico por run deve
ser alocado sob o lock do próprio run e persistido com o evento. Testar
leitura concorrente em duas transações do mesmo run e em runs diferentes.
[Seleção concorrente](https://www.postgresql.org/docs/17/sql-select.html#SQL-FOR-UPDATE-SHARE) ·
[Relógio do banco](https://www.postgresql.org/docs/17/functions-datetime.html#FUNCTIONS-DATETIME-CURRENT) ·
[Locks](https://www.postgresql.org/docs/17/explicit-locking.html)

A assinatura de idempotência usa a entrada normalizada pelo mesmo código
Rust, a revisão e o alvo parcial. O adaptador deve preservar a diferença
entre inteiros e valores decimais exigida pelos workflows. Uma coluna de
texto ou bytes pode guardar a assinatura; a igualdade de números em uma
coluna `JSONB` não deve decidir repetição. O teste de concorrência repete
o corpo exato e tenta reutilizar a chave com `1` no lugar de `1.0`.
[Tipos JSON no PostgreSQL](https://www.postgresql.org/docs/17/datatype-json.html)

## Aceitação experimental

| Capacidade | Critério |
| --- | --- |
| D01, D08 | Confirmar um run com revisão fixa, matar o worker após confirmar o primeiro nó e completar o próximo nó. Asserções contam a aplicação do checkpoint e conferem as saídas dos dois adaptadores. |
| D02–D04, D07 | Disputar a mesma etapa em duas conexões, renovar o lease válido e atrasar uma conclusão até concluir outro epoch. Esgotar tentativas em um run e conferir causa sanitizada e ausência de execução adicional. |
| D05, D11 | Admitir no limite com clientes simultâneos, repetir uma chave conhecida e rejeitar um novo pedido quando a capacidade estiver ocupada. Liberar capacidade por resolução e verificar uma nova admissão. |
| D06 | Intercalar dois escritores e um leitor paginado, atrasando o commit da primeira transação do run. O cursor expõe todo evento confirmado uma vez ao leitor sem reler páginas inteiras. |
| D09, D10 | Reexecutar o recorte puro na mesma revisão depois de nova publicação. Simular estado ambíguo de um efeito sem encaminhar a fixture. A compensação usa o contrato próprio. |
| D12 | Manter limites fixos e medir latência até a concessão, backlog, maior espera e tarefas concluídas por worker. A adaptação de janela fica condicionada a uma série de saturação e recuperação. |

Reusar `tests/durable.rs` e o harness de processos como fontes de cenários.
Um protótipo precisa de testes reais com duas conexões PostgreSQL. SQLite
não exerce o lock concorrente de linhas do PostgreSQL. As confirmações de
nós puros podem ser reaplicadas após perda de lease até a fronteira de
commit. Para efeitos, a unicidade depende da transação ou de uma chave
idempotente que o receptor reconhece. [Contrato D01–D12](durability.md)

## Carga e durabilidade comparáveis

Reusar a fixture linear de 20 e 100 nós, com 1 e 4 clientes e número
explícito de workers. Fixar perfil de build, máquina, limites de CPU e RAM,
checkpoint por nó, payload, polling e distribuição de entradas. Registrar
conexão e latência de ida e volta em separado da duração do servidor.
SQLite usa WAL com `synchronous=FULL`. O ensaio PostgreSQL deve verificar
`fsync=on`, `full_page_writes=on` e `synchronous_commit=on` no primário
local. O caso de energia, indisponibilidade de host e failover tem outras
premissas e exige ensaio próprio. Registrar mediana, p95, vazão, latência
de recuperação, profundidade da fila, disputa de locks e crescimento do
estado persistente. [Linha de base](local-performance-baseline.md) ·
[Configuração de WAL no PostgreSQL](https://www.postgresql.org/docs/17/runtime-config-wal.html)

## Estado das evidências

As garantias de referência motivam os testes de aceitação do adaptador.
O checkout atual usa `rusqlite`; não há driver PostgreSQL no runtime.
O preflight encontrou o cliente Docker, com acesso ao daemon indisponível
neste executor. Antes da prova de conceito, verifique um ambiente
PostgreSQL isolado por mecanismo autorizado. A CI da linha de base
exercita o motor SQLite existente; a disputa de conexões e a recuperação
no PostgreSQL fazem parte da próxima tarefa.

[Referências verificadas](evidence/distributed-queue-contract.json) ·
[Checkpoint](../rades/distributed-queue-contract-state.json)
