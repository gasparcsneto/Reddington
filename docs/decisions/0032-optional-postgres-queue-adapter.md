# ADR 0032 · Recorte opcional do adaptador PostgreSQL

**Estado.** Proposta de implementação incremental. SQLite continua o
backend local de referência. O primeiro recorte PostgreSQL serve à
qualificação controlada de workers concorrentes em workflows puros.
O uso multi-host depende de teste próprio de rede, recuperação e
operação. [Contrato da fila](../phase-1/distributed-queue-contract.md)

## Dados de decisão

A prova PostgreSQL 17.12 mostrou disputa com `SKIP LOCKED`, recusa de
lease antigo, assinaturas de entrada distintas, cursor por run e
recuperação após parada imediata. No ensaio SQL local com quatro
workers, a mediana do p95 de claim até conclusão foi 0,829 ms em SQLite
e 7,755 ms em PostgreSQL. A vazão mediana de conclusão foi 1.325,756 e
743,103 jobs/s, respectivamente. O lease de 250 ms dominou a retomada
observada. O percurso do cliente, incluindo socket e driver no
PostgreSQL, está dentro dessas medições.
[Prova de correção](../phase-1/distributed-postgres-probe.md) ·
[Medições comparáveis](../phase-1/distributed-queue-comparable-benchmark.md)

SQLite atende ao caso de um host com menor complexidade operacional e
melhor desempenho observado nesse recorte. PostgreSQL é candidato quando
a topologia exigir coordenação por uma autoridade transacional
compartilhada. A opção pressupõe medir a rede e os objetivos reais de
recuperação antes da adoção fora do laboratório. A decisão histórica de
filas permanece registrada junto às alternativas Redis e JetStream.
[ADR 0003](0003-execution-queue-comparison.md)

## Sequência proposta

1. Criar a costura do workflow puro no caminho atual. O worker `tick`
   já usa `ExecutionQueue`. O caminho HTTP usa `Arc<Mutex<SqliteStore>>`
   e `spawn_blocking`. Extrair o conjunto mínimo de testes reutilizáveis
   para `WorkflowStore`, `ExecutionQueue` e `ExecutionEvents`; executar
   a suíte contra SQLite e preservar os contratos HTTP e do Studio.
   Manter os recursos de perfis e ferramentas em seus módulos atuais.
2. No recorte experimental, fixar a seleção de backend na inicialização.
   Revisões, runs, etapas e eventos do mesmo workflow pertencem a uma
   autoridade transacional. A configuração PostgreSQL aponta a um banco
   descartável e explícito. Uma falha de configuração encerra o startup
   do modo escolhido para evitar filas divergentes. O build padrão e a
   configuração ausente continuam a usar SQLite.
3. Implementar em PostgreSQL apenas as operações do recorte puro, com
   migração de schema versionada. Os contratos atuais são síncronos;
   comparar drivers no pool bloqueante antes de alterar as interfaces
   do Tokio. Cada operação tem limite de espera e acesso restrito ao
   schema de execução. A autoridade PostgreSQL valida o lease após o lock.
   Revisão, recibo e evento são confirmados com a transição correspondente.
   A avaliação de driver inclui licenças transitivas, portabilidade e
   comportamento do pool sob saturação, antes da dependência opcional.
4. Qualificar duas instâncias de worker no mesmo executor em canal local
   privado. Reusar os testes de concorrência, expiração, deduplicação,
   checkpoints, eventos, replay, cancelamento e saturação. Verificar que o
   build padrão funciona sem serviço PostgreSQL e que a ativação
   explícita mantém a autorização do coordenador. Perfis, ICM, MCP,
   ferramentas com efeitos e Hermes preservam as fronteiras atuais.
5. Propor separadamente o experimento multi-host: canal autenticado,
   credenciais próprias por worker, limite de capacidade, latência de
   rede e falhas do coordenador ou do banco. Testar o comportamento antes
   de qualquer ativação externa. Migração de bancos existentes fica em
   etapa própria com exportação, restauração e validação de integridade.

## Critérios e lacunas

- O teste comum compara o contrato de entrada, saída, revisão fixada,
  estados terminais e cursor por run nos dois adaptadores para workflows
  puros. O editor e os clientes HTTP mantêm o mesmo significado.
- Configuração ausente ou modo padrão continua usando SQLite. O modo
  experimental recusa schemas e capacidades fora do recorte antes da
  admissão. Credenciais de banco ficam no serviço autorizado; logs
  preservam informações sanitizadas para correlação.
- Recuperação valida epoch, orçamento, resultado durável e eventos.
  Reenvio de efeitos externos segue exclusivamente as regras de
  reconciliação e idempotência do receptor.
- A adoção multi-host exige métricas de rede e fila, capacidade sob perda
  de worker, integridade após interrupção e um caso operacional que
  justifique a complexidade adicional. O ensaio local mede uma parcela
  desse custo.

Referências no código: [ports](../../src/ports.rs),
[worker](../../src/worker.rs), [composição HTTP](../../src/main.rs) e
[SQLite](../../src/sqlite.rs).

[Evidência do plano](../phase-1/evidence/distributed-adapter-plan.json) · [Checkpoint](../rades/distributed-adapter-plan-state.json)

## Autoridade do laboratório local

A configuração explícita usa socket Unix, banco, porta e papel. O método
`connect_unix` valida a configuração, limita conexão e consultas, fixa
`search_path=pg_catalog,reddington_pure` e retorna erro sanitizado na falha
de conexão. A composição padrão do aplicativo continua SQLite. Ativar outro
backend na inicialização do produto exige qualificação própria.

| Operação | Migração | Coordenador | Worker restrito |
| --- | --- | --- | --- |
| Criar e migrar schema de execução | Permitida e proprietária | Negada | Negada |
| Alterar versão do schema | Permitida | Negada | Negada |
| Publicar, admitir ou cancelar | Papel proprietário dispõe dos privilégios técnicos para manutenção | Permitida | Negada |
| Observar histórico e etapas | Permitida | Permitida | Permitida |
| Adquirir ou concluir lease via SQL | Autoridade administrativa do schema | Permitida | Negada |
| Assumir o papel de migração | Identidade própria | Negada | Negada |
| Assumir o papel de coordenador | Papel separado | Identidade própria | Negada |
| Criar tabelas temporárias ou ler schema privado | Fora do contrato de migração | Negada | Negada |

O laboratório abre conexões peer distintas com `session_user` e
`current_user` por papel. As identidades são mapeadas ao UID do próprio
teste. Isso qualifica os grants do banco entre papéis. Identidades de
processo independentes e credenciais operacionais exigem prova separada.
A fixture revoga os privilégios de `PUBLIC` no banco e em `public` e
verifica schema proprietário, grants efetivos e acesso negado fora do
schema. Uma tabela `runs` homônima no schema gravável do coordenador não
redireciona as consultas qualificadas do adaptador.

### Gate de identidade do lease

A coluna `worker` ainda representa o identificador que o chamador
autorizado envia ao port. O PostgreSQL limita a identidade da conexão
pelos grants. A comparação de lease ainda usa um identificador do
payload, sem vinculá-lo à conexão que recebeu a etapa. Por isso o papel
restrito fica somente leitura. O ensaio de processos anterior usa um
coordenador de laboratório confiável para demonstrar recuperação. Qualificar
workers com autoridade de escrita requer vincular a identidade autenticada
ao lease e testar que outro worker devidamente autenticado recebe uma
recusa ao usar o identificador ou a referência do lease alheio.

[Prova de autoridade local](../phase-1/distributed-postgres-local-authority-contract.md) ·
[Diretriz de supervisão](https://github.com/gasparcsneto/Reddington/pull/154#issuecomment-7761509097)

### Sessão autenticada de worker no laboratório

O intermediário local qualifica uma fronteira mais estreita. O serviço
confiável escolhe socket, banco e papel coordenador. A sessão do worker
abre outra conexão no mesmo endpoint e usa `session_user`, associado
ao grupo de autorização do laboratório. A tabela de etapas registra o
principal da concessão em campo distinto do rótulo apresentado pelo
chamador. Heartbeat, conclusão e falha validam esse principal, o epoch
e o tempo do banco dentro dos locks existentes. O papel SQL de worker
continua somente leitura. As escritas passam pelo intermediário com a
conexão do coordenador.

O port geral continua disponível ao coordenador para execuções legadas
do laboratório. A regra de lease distingue as concessões legadas
das vinculadas ao principal. O experimento qualifica a fronteira
lógica com papéis PostgreSQL reais no socket de teste. Autenticação de
processos independentes, provimento do intermediário e ativação fora do
laboratório seguem sujeitos aos gates do ADR.

[Prova de vínculo do principal](../phase-1/distributed-postgres-authenticated-worker-identity.md)
