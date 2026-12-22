# Qualificação Cloud Only

A base do lote é o PR #161 no SHA `ff19c126b6fd622a7777a0df0d957d79d80a0674`. O [checkpoint do PR #160](../rades/distributed-postgres-multihost-experiment-spec-state.json) preserva 148 tarefas concluídas, duas bloqueadas e SQLite como padrão. A decisão Cloud Only substitui as opções de infraestrutura pessoal do [parecer anterior](executor-readiness.md). O parecer fica no histórico do projeto.

## Capacidades e limites

| Ambiente | O que pode demonstrar | Limite |
| --- | --- | --- |
| Codex Cloud, executor atual | Build, testes com processos reais e rede loopback isolada. O daemon Docker respondeu à consulta autorizada. | A montagem observada para o executor comum é `cgroup2 ro`. O preflight negou a raiz. A resposta ao Docker não estabelece delegação ao operador Hermes nem outra máquina disponível. |
| GitHub Actions hospedado | Job Linux descartável, CI do SHA exato e um probe restrito de delegação da unidade. Docker pode oferecer serviços no mesmo job. | O resultado do probe comprova as capacidades apenas da instância usada pela CI. O job de auditoria não recebe o bundle aprovado nem executa a prova Hermes. Jobs distintos não fornecem uma rota privada entre si. |
| Dois executores independentes | Poderiam exercitar perda da rota ou de um host com identidades separadas. | Exigem topologia, rota privada, identidades e autorização verificadas. A configuração Cloud observada não tem essas vinculações. |

O [probe hospedado](../../scripts/rades/probe-hosted-runner.sh) emite o tipo de cgroup, a disponibilidade do daemon e o resultado da delegação. Só tenta a unidade descartável se o ambiente declara runner hospedado e existe `sudo -n` disponível. O processo da unidade roda com o UID do runner dentro de um subgrupo, com prazo fixo. Habilita controladores apenas no pai delegado daquela unidade e consulta o preflight real do supervisor. Não concede privilégios a outros serviços nem usa dados do proprietário. `delegation=preflight_passed` significa apenas que a delegação passou na checagem estática do operador.

[GitHub-hosted runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners) · [Service containers](https://docs.github.com/en/actions/tutorials/use-containerized-services/use-docker-service-containers) · [Delegação systemd](https://systemd.io/CGROUP_DELEGATION/)

## Hermes. Caminho Cloud Only

A validação do manifesto pode rodar sem cgroup. O primeiro comando confere digest, inventário e versões pinadas. Com `--bundle`, a checagem adicional lê o bundle real, exige montagem somente leitura e confere layout, propriedade, permissões, executáveis e hashes. Os dois modos emitem escopos distintos. Um manifesto aprovado não comprova o conteúdo montado.

```sh
python3 -B -m integrations.acp_manifest --manifest "$manifest" \
  --approved-sha256 "$approved_manifest_sha256"
python3 -B -m integrations.acp_manifest --manifest "$manifest" \
  --approved-sha256 "$approved_manifest_sha256" --bundle "$bundle_ro"
```

O primeiro caminho operacional é o runner hospedado existente quando houver evidência de cgroup delegado naquela classe de runner. Preparar uma rotina de qualificação isolada, executada somente em SHA revisado. Fixar um mecanismo autorizado para entregar o bundle e o manifesto aprovado ao job em leitura. Usar a rotina real do operador, sem retirar Bubblewrap, cgroup.kill, teardown ou a proteção de armazenamento. Confirmar limites agregados, cancelamento com trabalho ativo, cgroup vazio, journal e reserva liberada. Uma resposta positiva ao preflight não encerra esse gate.

Se a classe hospedada não fornecer delegação, a alternativa arquitetural é uma cápsula descartável por tentativa, com o limite aplicado de fora pelo runtime do executor. O desenho precisa demonstrar isolamento de filesystem e rede, quotas, contabilidade agregada de CPU/RAM/PIDs, aborto de toda a árvore, validação de cleanup e recuperação idempotente do slot. VM por tentativa fortalece a separação de kernel, aumenta tempo de partida e consome mais memória. Um container usa menos recursos, mas exige garantia de controle no host e evidência de que processos e sockets da tentativa não escapem do recorte. Nenhuma das opções pode ser promovida a substituta sem revisão dos critérios, medições e aprovação expressa. A infraestrutura proposta reutiliza a capacidade hospedada existente quando ela satisfizer os testes e a quota existente.

## PostgreSQL. Transporte explícito

`postgres-tls` é uma feature opcional adicional. A entrada Unix `TcpTlsEndpoint` recebe endereço TCP numérico, nome DNS esperado, banco e CA explícita. O provedor OpenSSL verifica cadeia e nome, exige TLS 1.2 ou superior e ALPN `postgresql`. A seleção usa negociação direta de PostgreSQL 17+, com TLS obrigatório. O adaptador não consulta DNS para escolher outro endereço. Não há modo de ignorar a validação ou fallback para outro backend nessa entrada. A configuração do produto segue SQLite e `connect_unix` continua disponível. O build com TLS usa a biblioteca OpenSSL do sistema. O inventário das crates e os avisos distribuídos acompanham o [escopo opt-in](../../audit/licensing/postgres-experimental-dependencies.csv).

O certificado cliente é opcional no tipo e obrigatório quando o servidor seleciona autenticação por certificado. Para mTLS, o operador fornece cadeia e chave PEM de forma local e protegida. A chave deve ser um arquivo regular e privado, do UID efetivo, sem symlink final. O pai deve estar sob controle do operador. A leitura tem limite e o buffer é apagado ao sair. O módulo não fornece autenticação por senha. O broker abre uma sessão de cada papel no mesmo endpoint, exige os dois certificados no caminho de worker e mantém a autoridade vinculada ao principal SQL verificado. Erros são sanitizados, com SQLSTATE quando disponível.

Cada chamada de conexão faz uma tentativa. A conexão de socket, handshake e login têm orçamento de três segundos. A sessão conserva `statement_timeout` de 5 s, `lock_timeout` de 2,5 s e limite de inatividade de rede de 8 s, além do timeout TCP no Linux. Os limites de I/O são de inatividade após o login, não um SLA fim a fim. Uma sessão mantida ociosa pode ter de ser reaberta. O chamador reabre explicitamente a conexão, com o mesmo endpoint e identidade, e consulta o estado antes de emitir outra mutação. A reabertura não executa operações anteriores. Para uma submissão cujo resultado ficou incerto, reusar exatamente a mesma chave idempotente, revisão e entrada. Operações sem chave exigem reconciliação antes de repetir. A chave preserva um recibo no mesmo banco durável e não concede garantia de exatamente uma vez a efeitos externos.

### O que cada teste valida

- **Multi-instância no mesmo host.** PostgreSQL real e cliente Rust em processos distintos, namespace com loopback apenas. A fixture verifica mTLS, recusa de CA ou nome divergente, ausência de certificado, cadeia cliente não confiável, divergência de papel, rejeição de um servidor TLS sem ALPN e ausência de downgrade. Exercita um handshake parado, lock com timeout, perda de conexão, reabertura e replay idempotente do recibo. O estado final e os eventos são verificados via controle Unix independente. As medições alternam consultas de estatística em conexões aquecidas. São medidas de loopback sem custo de abertura e sem inferência de desempenho de rede.
- **Multi-container no mesmo host.** O próximo ensaio pode usar um job Linux com serviço PostgreSQL 17, imagem fixada, DNS de rede privada do job e certificados de fixture. Cliente e serviço separados em containers exercitam resolução, endereçamento e isolamento por namespace. Compartilham kernel, storage subjacente e falha do host. A disponibilidade do daemon é evidência de viabilidade, separada da execução desse ensaio.
- **Multi-host real.** Requer ao menos dois kernels e domínios de host independentes conectados pela rota privada aprovada, com identidades específicas e interrupções coordenadas. Dois jobs hospedados e separados não têm, por si, a conectividade necessária. A preparação de transporte não altera o gate nem prova RTO, durabilidade ou failover entre máquinas.

```sh
# Executar dentro de um namespace isolado com apenas loopback no Codex Cloud.
python3 tests/postgres_tls_smoke.py --bin-dir /path/to/postgresql/17/bin
python3 tests/postgres_tls_smoke.py --bin-dir /path/to/postgresql/17/bin --release
```

[Negociação direta PostgreSQL 17](https://www.postgresql.org/docs/17/libpq-connect.html) · [Matriz H1–H7](distributed-postgres-multihost-experiment-spec.md) · [Requisitos do proprietário](https://github.com/gasparcsneto/Reddington/pull/160#issuecomment-7762765429)

## Continuidade RADES

Automatizar no job existente os testes, lint opt-in e registro sanitizado das capacidades. Persistir os resultados por SHA. Uma futura qualificação deve executar em VM hospedada efêmera com configuração fixada, prazo, limite de tentativa e conjunto de artefatos aprovados; as duas tarefas originais permanecem bloqueadas até evidência completa. O proprietário precisa aprovar uma vez o inventário e o mecanismo de entrega do bundle e, para H1–H7, a topologia hospedada privada, as identidades, as falhas autorizadas e qualquer custo adicional. Sem essa autorização, preservar o checkpoint e as evidências disponíveis, sem provisionar hosts, habilitar o backend em produção ou criar credenciais reais.
