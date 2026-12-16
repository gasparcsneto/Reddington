# ADR 0003 · Fila do motor de execução

**Estado.** Proposta. Manter A como referência local para o futuro recorte Rust. A decisão de implementação segue o gate do produto.

## Medições de substrato

Foram três rodadas de 200 operações de 128 bytes por alternativa, em ordem ABC, BCA e CAB. Um cliente Python executou cada operação até a confirmação antes de iniciar a próxima. SQLite 3.53.1 usou WAL e `synchronous=FULL`. B usou PostgreSQL 17.7 e Redis Streams 7.4.7 com AOF `everysec`. C usou PostgreSQL 17.7 e NATS JetStream 2.12.3, stream em arquivo e uma réplica. B e C confirmaram o registro do job no PostgreSQL, publicaram no broker, gravaram efeito e estado em uma transação PostgreSQL e confirmaram o ACK. A usou transações locais para enfileirar, assumir e concluir. [Dados](../../audit/n8n/continuity-002/storage-results.json) · [Código](../../audit/n8n/continuity-002/storage_bench.py)

| Mediana das rodadas | A · SQLite | B · PostgreSQL + Redis | C · PostgreSQL + JetStream |
|---|---:|---:|---:|
| Operações/s | 1.049,52 | 327,23 | 277,65 |
| Latência p50 / p95 / p99 | 0,998 / 1,283 / 1,601 ms | 2,616 / 5,098 / 8,534 ms | 3,031 / 5,103 / 8,042 ms |
| CPU do cliente por 200 operações | 0,034 s | 0,126 s | 0,147 s |
| CPU dos serviços por 200 operações | Sem serviço separado | 0,11 s | 0,17 s |
| RSS do cliente ao fim do caso | 41,3 MiB | 41,2 MiB | 41,3 MiB |
| RSS agregado dos processos de infraestrutura | Sem serviço separado | 219,3 MiB | 229,2 MiB |

O RSS dos serviços soma processos e pode contar páginas compartilhadas mais de uma vez. O cliente carregou as mesmas bibliotecas Python durante a rodada. A CPU de serviços vem de amostras dos processos Linux, em unidades de 10 ms, com atividade de fundo residual e observadores fora do intervalo cronometrado. A primeira instrumentação via cgroup agregava processos do ambiente, portanto a tabela usa contadores de processo. As medições caracterizam este perfil local, com relay de loopback e persistência configurada para o laboratório. Quórum, WAL remoto, picos concorrentes, custo de serialização Rust e equivalência de fsync/RPO não foram medidos. A separação entre B e C é pequena em relação à variabilidade entre rodadas.

## Recuperação, operação e segurança

| Critério | A · fila integrada | B · PostgreSQL e Redis | C · mensageria distribuída |
|---|---|---|---|
| Autoridade de estado | Um banco para jobs, leases e efeitos locais. Relação entre transição e efeito pode ser atômica. | PostgreSQL como autoridade, Redis como transporte. Outbox transacional, reconciliação e idempotência são necessárias para fechar a janela entre commit e publicação. | PostgreSQL como autoridade nesta medição, JetStream como transporte. Os mesmos cuidados de dupla escrita se aplicam. |
| Recuperação observada | Uma transação confirmou efeito sem marcar o job concluído. Após reabrir o arquivo, a retomada explícita encontrou a restrição UNIQUE e preservou um efeito. Mediana 1,16 ms depois de iniciar a retomada. | Após confirmar um efeito sem ACK, `XAUTOCLAIM` reassumiu a mensagem. O segundo efeito foi rejeitado pela mesma chave. Mediana 854 ms, incluindo o limiar de inatividade de 800 ms e a espera de polling de 850 ms. | O consumidor recebeu a mensagem novamente após o ACK expirar. Confirmou após deduplicar o efeito. Mediana 804 ms com `ack_wait` de 800 ms. |
| Operação | Dependência de arquivo local, backup consistente, um escritor por vez. Requer monitorar fila, leases e espaço em disco. | Dois serviços persistentes, conexões e política de AOF, retenção, failover, migração e reprocessamento. | Dois serviços persistentes no recorte medido. Replicação distribuída amplia topologia, custo de quorum, monitoramento e política de streams/consumers. |
| Segurança | Menor superfície de rede. Permissões de arquivo, autorização de job e isolamento do executor ainda são necessários. | Autenticação e TLS por serviço em implantação, credenciais segregadas e deduplicação no receptor. A configuração de laboratório foi local. | Autenticação/TLS, escopo por account/subject, quotas e limites de entrega. A configuração de laboratório usou token e uma réplica. |
| Escala | Adequada como hipótese para instalação individual. Escrever de múltiplos hosts e compartilhar arquivo exigem outra estratégia. | Vários workers. Medir contenção no PostgreSQL e filas sob falha e tráfego antes de adotar broker obrigatório. | Potencial para vários consumidores independentes e replay durável. Medir consenso, persistência e limites de armazenamento em múltiplos hosts. |

Os tempos de recuperação usam condições distintas e não comparam disponibilidade entre arquiteturas. As réplicas experimentais não simularam perda de energia nem efeitos reais de terceiros. Repetir depois com durabilidade e carga equivalentes, leases cercados e armazenamento de artefatos.

## Alternativas e critério de adoção

A arquitetura local A é a referência de menor superfície operacional. Para implantação distribuída, comparar primeiro PostgreSQL sozinho com fila transacional e `FOR UPDATE SKIP LOCKED`. Esse caso pode atender múltiplos workers sem um segundo serviço e ainda não foi medido. Redis Streams fica como transporte opcional se o teste distribuído mostrar benefício operacional concreto. JetStream é candidato quando houver consumidores independentes, retenção e replay. RabbitMQ com quorum queues é uma alternativa para roteamento e ACK por fila. Kafka é pertinente para log particionado e replay de feeds, com custo adicional para coordenar efeitos e progressão de offsets. [SQLite WAL](https://sqlite.org/wal.html) · [PostgreSQL](https://www.postgresql.org/docs/17/sql-select.html) · [Redis Streams](https://redis.io/docs/latest/develop/data-types/streams/) · [JetStream](https://docs.nats.io/nats-concepts/jetstream) · [RabbitMQ quorum](https://www.rabbitmq.com/docs/quorum-queues) · [Kafka](https://kafka.apache.org/documentation/)

A visão proposta preserva interfaces para leases, políticas de fila, confirmação e receipts idempotentes. A validação seguinte deve usar as mesmas garantias de fsync e recuperação para os candidatos, aumentar paralelismo de workers e introduzir falhas de rede, reinício e disputa de leases. [Plano de validação](../architecture/validation.md)

## Medição do substrato transacional local

O ensaio posterior usou SQLite e PostgreSQL com as mesmas etapas de
admissão, lease e conclusão, commits duráveis e payloads sintéticos. O
resultado informa a próxima decisão de adaptador opcional. A linha de
base anterior do motor e o ensaio de brokers exercitam fronteiras
operacionais diferentes. [Método e amostras](../phase-1/distributed-queue-comparable-benchmark.md)
