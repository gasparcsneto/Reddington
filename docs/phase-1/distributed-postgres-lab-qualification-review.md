# Parecer de qualificação do laboratório PostgreSQL

**Parecer.** O laboratório qualifica workflows puros IR 1 com nós manual
e set em PostgreSQL 17.12, por socket Unix no mesmo host. A seleção do
backend continua explícita no laboratório. SQLite segue como referência
e padrão do aplicativo. A promoção do PostgreSQL permanece condicionada
a startup operacional, autoridade de processo, recuperação e transporte
multi-host.

## Evidência reconciliada

O inventário de evidências vincula as provas e revisões aos SHAs e
execuções de CI aprovados. A CI reproduz a suíte padrão e compila todos
os alvos com a feature opcional. Os contratos PostgreSQL usam clusters
locais descartáveis e resultados separados.

| Recorte | Evidência verificada | Limite |
| --- | --- | --- |
| Port e persistência | Revisão fixada, commits de etapas e eventos, cancelamento e replay. Cinco casos comuns exercitados em SQLite e PostgreSQL. | Workflows IR 1 manual/set. |
| Admissão | Um recibo entre conexões concorrentes, distinção numérica, limite de fila e rollback de run, etapas e evento. | O lock de admissão serializa escritores. |
| Leases | Titular, epoch e relógio após os locks, com rejeição tardia para heartbeat, conclusão e falha. | Prova local com relógio do banco. |
| Processos | Dois workers em processos distintos. O sobrevivente retomou a etapa após SIGKILL e confirmou conclusão durável. | Uma amostra de 5,004 s com lease de 5 s, em build de teste. |
| Identidade | Papéis peer distintos, grants mínimos, isolamento de schema, principal persistido e recusa de mutações cruzadas. | Os papéis do laboratório são mapeados ao mesmo UID de teste. |
| Recuperação do banco | Parada imediata, erro sanitizado, reconexão explícita e retomada após expirar lease, com histórico coerente. | Operação no mesmo cluster isolado. |
| Dependências | Driver PostgreSQL opcional fixado em 0.19.15. Checksums e termos de 58 entradas adicionais, com 41 no grafo Linux ativo. | Plataformas fora das provas e avisos sobre derivação de SDK continuam relevantes para distribuição. |

## Desempenho e decisão

O [ensaio comparável em SQL](distributed-queue-comparable-benchmark.md)
usou 128 jobs por combinação, três rodadas e commits duráveis equivalentes.
Com quatro workers, o p95 de claim à conclusão foi de 0,829 ms em SQLite
e 7,755 ms em PostgreSQL. A mediana de vazão foi de 1.325,756 e 743,103
jobs/s, respectivamente. O ensaio inclui o socket e o cliente PostgreSQL.
O executor tinha quota de quatro CPUs e limite de 16 GiB. O corte mede
o substrato SQL e deve ficar separado da amostra de recuperação e dos
futuros benchmarks de runtime.

A avaliação conserva SQLite como escolha inicial para um host. O próximo
ensaio usa o port Rust de ponta a ponta com o mesmo grafo, dados sintéticos,
durabilidade equivalente e concorrência fixa. Resultados de debug e
release, CPU e memória do cliente e servidor, latência e vazão terão
registros próprios. Uma amostra de recuperação permanece separada de
latência e vazão de execução.

## Gates para promoção

1. Validar seleção explícita, falha fechada, configuração sanitizada e
   limites operacionais no entrypoint autorizado do serviço.
2. Prover autenticação de processos com identidades e credenciais
   distintas, privilégio mínimo, fronteira do intermediário e revogação.
3. Qualificar queda de rede, permissão, saturação, reconexão do serviço,
   limites de recursos, ordem dos eventos e recuperação sem efeitos
   externos duplicados em cenários controlados.
4. Medir a topologia multi-host com transporte autenticado e critérios
   de RTO, capacidade e operacionalização aprovados antes de promoção.
5. Preservar escopo puro, SQLite padrão e o bloqueio de isolamento do
   Hermes. A última consulta ao executor ainda mostrou montagem
   `cgroup2` somente leitura.

A próxima tarefa autorizada é o benchmark local do port. Os PRs da
pilha permanecem em rascunho e a decisão sobre promoção pertence ao
gate de arquitetura.

[ADR 0032](../decisions/0032-optional-postgres-queue-adapter.md) ·
[Inventário de evidências](evidence/distributed-postgres-lab-qualification-review.json) ·
[Checkpoint](../rades/distributed-postgres-lab-qualification-review-state.json)
