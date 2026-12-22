# Preparação dos executores do Reddington

A preparação parte do PR #160, SHA `dddd8133c4626bcc7589eaa6389e225e57bec3dc`. O RADES confirmou a CI `49742326603`, 148 de 150 tarefas concluídas e fila sem tarefa elegível. O [checkpoint](../rades/distributed-postgres-multihost-experiment-spec-state.json) continua sendo a autoridade de retomada. SQLite permanece a configuração padrão.

| Pendência | Diagnóstico | Condição para retomar |
| --- | --- | --- |
| Qualificação Hermes ACP | O preflight do executor Cloud retornou `cgroup_read_only`. | Executor autorizado com cgroup v2 delegado ao UID do operador, bundle aprovado e recursos de isolamento validados. |
| PostgreSQL multi-host | A topologia autorizada e as identidades operacionais seguem pendentes. O port experimental abre conexões Unix locais com `NoTls`. | Aprovar a topologia e o vínculo de identidades. Qualificar um transporte TCP autenticado e a configuração explícita do backend antes de H1–H7. |

[Atestação do PR #160](https://github.com/gasparcsneto/Reddington/pull/160#issuecomment-7762626087) · [Requisitos do proprietário para H1–H7](https://github.com/gasparcsneto/Reddington/pull/160#issuecomment-7762765429) · [Evidência desta preparação](evidence/executor-readiness.json)

## Alternativas e decisão

| Opção | Custo incremental | Operação e segurança | Uso recomendado |
| --- | --- | --- | --- |
| Linux dedicado já disponível | Sem nova assinatura, com energia e manutenção locais. | Caminho curto para cgroup v2 e systemd. Dedicar o host ou uma VM ao ensaio e aplicar limites por projeto. | Primeira escolha se houver máquina Linux x86-64 disponível. |
| VM Linux local | Sem nova assinatura usando equipamento e hipervisor já disponíveis. | Snapshot, rede privada e convidados descartáveis. Cada VM tem kernel próprio. | Primeira escolha no MacBook Intel ou em host Linux compartilhado. |
| Linux no MacBook Apple Silicon | A virtualização ARM nativa usa equipamento existente. | O convidado ARM exige qualificar o bundle e seus hashes para a arquitetura. Emulação x86 tem custo de CPU e latência a medir. | Preferir um host x86-64 já disponível para o primeiro Hermes. |
| GitHub Actions self-hosted | A máquina, energia e administração continuam sob responsabilidade do operador. | Usar VM efêmera e job manual com acesso restrito a SHAs revisados. Preservar a CI de PRs no runner hospedado atual. | Adiar até o ensaio manual em VM ser reproduzível. |
| VPS Linux com virtualização completa | Custo recorrente e eventual cobrança de disco, tráfego e backup. | Confirmar acesso ao kernel convidado, cgroup v2 e política de firewall. Hosts com isolamento por contêiner exigem checagem de delegação do fornecedor. | Considerar somente com aprovação explícita de orçamento e necessidade. |

O caminho de menor custo é reaproveitar um Linux x86-64 ou uma VM Linux nesse hardware. Trate custo incremental de serviço igual a zero como hipótese condicionada à disponibilidade do equipamento. Energia, disco e horas de manutenção continuam sendo recursos. A versão do sistema, o hypervisor e a arquitetura do host precisam ser confirmados no inventário autorizado.

[Virtualização Linux no Mac](https://developer.apple.com/documentation/virtualization/running-linux-in-a-virtual-machine) · [Delegação em systemd](https://systemd.io/CGROUP_DELEGATION/) · [Segurança de runners](https://docs.github.com/en/actions/reference/security/secure-use#hardening-for-self-hosted-runners)

## Requisitos iniciais

Os tamanhos de máquinas abaixo são estimativas para executar um ensaio por vez. Ajuste após observar consumo. Os limites do turno Hermes vêm do código e têm a palavra final.

| Componente | Ponto de partida |
| --- | --- |
| Convidado Hermes | Linux x86-64, 2 vCPU, 4 GiB RAM, 20 GiB livres para SO, checkout, artefatos de build e bundle. Preferir kernel Linux 6.1+ com `cgroup.kill`, cgroup v2 unificado e systemd 254+ para o procedimento abaixo. |
| Runtime Hermes | Bubblewrap, Python de sistema em `/usr/bin/python3`, namespaces permitidos sob as políticas do SO, CPython 3.14 no bundle e binário/weights fixados. Rust 1.92 e toolchain do projeto para build, quando necessário. |
| Restrições do turno | 1 CPU, 2 GiB sem swap, 64 processos e área gravável privada sobre filesystem dedicado de até 64 MiB. O manifesto limita o bundle a 4 GiB, com montagem somente leitura. |
| VM PostgreSQL e VM de execução | 2 vCPU, 4 GiB RAM, 20 GiB livres por VM como ponto de partida. Linux, PostgreSQL 17.12 na primeira rodada, DNS privado e coleta local de métricas. Dimensionar volume e espaço para WAL conforme o orçamento do ensaio. |
| Host compartilhado | 16 GiB de RAM e 60 GiB livres são um ponto de partida para duas VMs pequenas simultâneas. Somar a terceira VM para failover, snapshots e folga do SO. |

[Limites do supervisor](../../integrations/acp_supervision.py) · [Manifesto](../../integrations/acp_manifest.py) · [Referência de `DelegateSubgroup=`](https://www.freedesktop.org/software/systemd/man/latest/systemd.resource-control.html#DelegateSubgroup=)

## Hermes. Provisionamento e aprovação

1. O proprietário aprova a máquina, o SO, o UID de serviço dedicado e a disponibilidade do bundle. Um administrador prepara um checkout do SHA aprovado em caminho protegido e cria áreas separadas, por exemplo `/var/lib/rdd-acp/state` e `/run/rdd-acp/scratch`, com modo 0700 e dono igual ao UID do serviço. Fazer backup apenas do estado privado, conforme política do operador.
2. Montar o scratch como filesystem exclusivo com capacidade total de até 64 MiB, por exemplo tmpfs com `size=64m,nosuid,nodev` e propriedade do operador. Uma cota de diretório em filesystem maior pode falhar na checagem por `statvfs`. Usar um caminho curto por causa dos sockets AF_UNIX.
3. Montar a origem do bundle em um destino somente leitura, fora dos diretórios privados e das montagens comuns. Fixar o caminho absoluto **antes** de preparar `venv/pyvenv.cfg` e o manifesto. Conferir arquitetura, fontes, hashes e manifesto aprovado por canal protegido. Dedicar um diretório privado persistente ao journal. Nenhum hash autorizado é derivado automaticamente de um bundle encontrado em disco.
4. Usar um serviço do systemd com `User=` dedicado, `Delegate=cpu memory pids` e `DelegateSubgroup=control`. O supervisor roda no filho `control`. O cgroup pai fica sem PIDs diretos e com os controladores habilitados para as reservas irmãs. Não delegar a raiz, executar como root, alterar políticas globais de isolamento ou desabilitar Bubblewrap para obter um resultado positivo.

### Execução reproduzível do preflight

Exemplo **para o administrador do executor aprovado**. Os caminhos e a conta são exemplos. O SHA do manifesto é recebido da aprovação e o checkout é a árvore revisada. `systemd-run --wait --pipe` devolve o resultado do programa. Em ambientes antigos que não suportam `DelegateSubgroup=`, use uma imagem suportada ou submeta uma configuração de delegação equivalente a revisão separada.

```bash
sudo systemd-run --unit=reddington-hermes-lab --wait --pipe --collect \
  -p User=reddington-acp -p WorkingDirectory=/opt/reddington \
  -p 'Delegate=cpu memory pids' -p DelegateSubgroup=control \
  -p KillMode=control-group -p RuntimeMaxSec=300 \
  /usr/bin/bash -euc '
    group=$(awk -F: '\''$1=="0" && $2=="" {print $3}'\'' /proc/self/cgroup)
    test "$group" = /system.slice/reddington-hermes-lab.service/control
    parent="/sys/fs/cgroup${group%/control}"
    test -O "$parent"
    processes=$(cat "$parent/cgroup.procs")
    test -z "$processes"
    printf "%s\n" "+cpu +memory +pids" > "$parent/cgroup.subtree_control"
    exec scripts/rades/check-hermes-executor.sh "$parent" "$@"
  ' bash /var/lib/rdd-acp/state /run/rdd-acp/scratch \
  /opt/rdd-bundle /opt/rdd-manifest.json "$approved_manifest_sha256"
```

O script do repositório reutiliza o preflight do operador. Ele valida o cgroup, isolamento do armazenamento, runtime e bundle sem lançar o Hermes. O comando do administrador tem uma escrita deliberada no `cgroup.subtree_control` do serviço delegado. Nenhum provisionamento de host ou validação com delegação real foi executado nesta preparação.

### Qualificação e recuperação

- Em um turno sintético aprovado, reutilizar a mesma unidade, UID, cgroup e caminhos, com o comando do [operador sem `--check`](hermes-acp-local-operator.md). Verificar associação dos processos à tentativa, leitura dos limites, streaming, conclusão, cancelamento e limpeza. Usar somente o turn ACP textual já qualificado localmente.
- Em uma execução isolada adicional, interromper o operador com um turno ativo e conferir a recuperação no mesmo slot. Preservar estado e journal, confirmar que o serviço anterior parou, manter o mesmo nome de unidade e os mesmos caminhos. A reserva seguinte reconcilia a tentativa anterior antes de admitir uma nova. Se a limpeza não for comprovada, manter a admissão fechada e escalar ao operador. Evitar deletar journal ou lock como mecanismo de recuperação.
- Guardar somente contadores, código de saída, SHA, eventos sanitizados e prova do cgroup vazio. O teste de transporte com fixture e o preflight estático têm aceitação distinta do teste de limites e cancelamento em cgroup real. Qualificação não habilita o Hermes para perfis de produção.

[Operador local](hermes-acp-local-operator.md) · [Contrato de reserva e teardown](hermes-acp-local-supervision-core.md)

## PostgreSQL. Topologia autorizável e recuperação

A topologia mínima para H1–H7 usa **dois convidados independentes** com rede privada do hipervisor. Fixar os nomes DNS antes de emitir certificados.

| Convidado | Processos | Fronteira |
| --- | --- | --- |
| VM A | PostgreSQL primário e worker A em contas distintas | Listener somente na interface privada. O worker também usa o caminho TLS planejado para a carga. |
| VM B | Coordenador e worker B em contas distintas | Acesso ao primário apenas pela rota privada. O coordenador responde pela mutação no broker. |
| VM C, fase separada | Standby PostgreSQL com disco próprio | Replicação e promoção somente após autorização adicional do cenário de failover. |

Duas VMs no mesmo computador permitem testar kernels distintos, identidade e perda de rota ou de processo com hardware existente. O hipervisor, a energia, o storage físico e a rede física continuam sendo domínios de falha compartilhados. A medição multi-host de produção e a perda de um host físico exigem duas máquinas físicas autorizadas. A VM C pode ficar no mesmo hipervisor para exercitar o protocolo em laboratório, com essa limitação registrada. Nenhum ambiente externo ou listener foi provisionado.

### Contrato de identidade e de transporte

Proposta para aprovação do proprietário. Usar **mTLS** para o cliente PostgreSQL. O cliente verifica a CA e o nome DNS do servidor, com comportamento equivalente a `verify-full`, e a instância usa autenticação `cert` com mapa explícito de identidades. Aplicar regras a origens e bancos específicos, negar conexão sem TLS e manter uma regra de negação após as permissões. Usar credenciais separadas para o plano administrativo.

| Identidade do processo | Identidade de cliente | Principal SQL e escopo |
| --- | --- | --- |
| Coordenador | Certificado dedicado ao coordenador | `rdd_coordinator`, mutações do port via broker |
| Worker A e worker B | Um certificado distinto por processo, com mapeamentos separados | `rdd_worker_a` e `rdd_worker_b`, leitura e associação do lease por identidade verificada |
| Migração | Credencial distinta, temporária e fora das VMs de worker | Principal de DDL limitado ao schema experimental |
| Replicação, fase C | Certificado dedicado ao standby | Principal de replicação sem privilégios de aplicação |

O mapa deve ser explícito e revisado, por exemplo associando o nome completo do certificado ao login autorizado. A identidade usada pelo broker vem da sessão autenticada, com checagem de `session_user` e autorização, sem aceitar autoridade de campos do pedido. A etapa grava principal, epoch e informações do lease conforme o contrato vigente. O port Rust atual usa socket Unix. A implementação do transporte TCP/TLS precisa de lote autorizado próprio, com revisão de dependências e do mapeamento entre o cliente TLS e a sessão SQL. Validar PostgreSQL com `psql` verifica uma parte da configuração. A aceitação depende do cliente real do Reddington. Em seleção explícita de PostgreSQL, configuração inválida ou TLS recusado encerram a admissão, sem fallback para SQLite, socket Unix ou canal sem TLS.

Antes de H1–H7, executar a matriz defensiva abaixo **apenas** no laboratório autorizado, com certificados descartáveis e dados sintéticos. Comparar com o caso positivo e observar os contadores por sessão autorizada independente.

| Caso negativo | Critério de aceitação |
| --- | --- |
| CA não confiável ou nome DNS divergente | Rejeição antes da operação SQL. |
| Certificado expirado, ausente ou inválido | Rejeição da sessão cliente. |
| Identidade autenticada sem mapeamento ou solicitando outro papel | Acesso recusado e nenhuma alteração de lease. |
| Configuração de teste que tenta conexão sem TLS ou fallback de backend | Falha fechada no cliente e no servidor. |
| Identidade revogada | Conexões novas recusadas e sessões antigas tratadas conforme a política aprovada de revogação. |

Cada recusa deve gerar código de erro sanitizado e preservar contagem de runs, checkpoints, recibos e eventos. Conservar somente nomes lógicos, SHAs e métricas. Chaves privadas ficam sob responsabilidade das VMs e do mecanismo de segredos aprovado, fora de Git e da evidência.

[Autenticação por certificado](https://www.postgresql.org/docs/17/auth-cert.html) · [TLS PostgreSQL](https://www.postgresql.org/docs/17/ssl-tcp.html) · [Validação de nome no cliente](https://www.postgresql.org/docs/17/libpq-ssl.html) · [Especificação H1–H7](distributed-postgres-multihost-experiment-spec.md)

### Execução futura, failover e integridade

1. Fixar SHA, PostgreSQL, DNS, ACL, diretórios e parâmetros de durabilidade. Configurar backup base e WAL em destino controlado. Validar restauração isolada antes das interrupções. Checar funcionamento em SQLite pela configuração padrão.
2. Conferir TLS e permissões usando a aplicação real. Admitir workflow sintético com chave de idempotência e inventário de recibos esperado. Baseline com um worker em cada VM. Executar H1–H7 na ordem do contrato e interromper caso o isolamento de papéis, o limite ou a integridade falhe.
3. Na fase C, começar com promoção manual. Deter o primário antigo ou isolá-lo de escrita com fencing comprovado, verificar WAL e progresso do standby, promover e então trocar o endpoint aprovado. Reintegrar o primário antigo somente após reconstrução ou procedimento de rewind compatível com a nova timeline. Restaurar em ambiente isolado caso o fencing, a timeline ou a integridade sejam incertos. Automação de promoção exige avaliação própria de quórum e partições.
4. Para replicação síncrona, explicitar o nível de confirmação, o standby exigido e o comportamento sob partição. Para replicação assíncrona, medir perda dos commits já confirmados, usando recibos e LSNs. Não inferir RPO zero a partir de replay, promoção ou teste local. Verificar chave idempotente, epoch, principal, resultado e sequência de eventos depois de recuperar conectividade e restabelecer o serviço.
5. Medir RTO da falha até o serviço disponível e até a primeira conclusão durável, separadamente. Instrumentar ocupação de fila, conexões TLS, latência p50/p95, CPU, RAM e taxa de erros, WAL, lag e timeline. Coletar métricas sem expor payloads, nomes privados ou material de autenticação. Mantêm-se os limiares preliminares do protocolo até definição do orçamento operacional real.

[Streaming replication e failover](https://www.postgresql.org/docs/17/warm-standby.html) · [Recuperação com WAL](https://www.postgresql.org/docs/17/continuous-archiving.html) · [Experimento e gates no ADR](../decisions/0032-optional-postgres-queue-adapter.md)

## Infraestrutura reutilizável

Começar por uma imagem Linux fixada e provisionamento repetível por manifesto. Instanciar uma VM descartável por projeto com contas, redes, credenciais e storage próprios. Dar a cada VM limites de CPU, RAM, processos e disco e um diretório de estado do RADES por repositório. Usar imagens, dependências, builds e checkouts fixados por versão e SHA. Manter cache de artefatos verificados em leitura e mover logs sanitizados por canal autenticado. Preservar apenas ledgers e artefatos explicitamente autorizados entre restaurações.

O possível compartilhamento com DukeOS e HIRS-Ultra é de imagem e versões de ferramenta. Usar VMs, credenciais, filas, políticas e caches graváveis separados por projeto. Nenhum desses projetos é provisionado nesta etapa. Para começar, um operador aciona uma execução curta, com timeout, orçamento e lease do RADES. Automatizar, após aprovação, snapshot limpo, reaplicação do manifesto, verificação de SHA/CI, coleta de recibo sanitizado, descarte da VM e restauração em falha. A restauração não apaga a reserva nem substitui a reconciliação do lease.

Codex Cloud mantém o checkout, a revisão e o handoff. O executor delegado é um destino de ensaio separado. Uma integração futura usa runner autorizado ou execução do Codex CLI no host, dentro de identidade e limites próprios. O acesso direto a hosts locais por Codex Cloud precisa ser verificado como configuração de rede separada. Comentários e CI são dados para o handoff. A interação verificada nesta preparação não registra runner nem agenda novo trabalho.

[Codex Cloud Environments](https://developers.openai.com/codex/cloud/environments/) · [CLI não interativo do Codex](https://developers.openai.com/codex/noninteractive/) · [Continuidade do RADES](../rades/ci-continuity.md)

## Automação e decisões do proprietário

| Automatizável com a infraestrutura já aprovada | Aprovação ou ação do proprietário |
| --- | --- |
| Validar checkout limpo, SHA, CI, hash de artefatos, disponibilidade de cgroup e os diretórios privados. | Indicar o host, arquitetura, conta administradora, UID delegado, imagem do SO e janela do ensaio Hermes. Aprovar o manifesto do bundle antes de qualquer turno. |
| Aplicar o manifesto de configuração repetível dentro da VM de teste, registrar recursos, verificar streaming, cancelamento, recuperação e recibos. | Autorizar o provisionamento local, as mudanças de systemd/montagem e o teste de interrupção no host indicado. |
| Verificar DNS, TLS, esquemas, papéis e invariantes de banco nos hosts autorizados, executar H1–H7 e registrar os resultados. | Autorizar as duas VMs/hosts, rota privada, acessos, papéis, política de CA, responsável por certificados, janela de falhas e limite de despesa. Aprovar separadamente o standby, a política de promoção e qualquer teste em outro domínio de falha. |
| Manter uma consulta determinística, preservar o ledger e reconciliar um lease existente. | Autorizar qualquer registro de runner, credencial nova ou acesso remoto. Autorizar adoção em produção separadamente do laboratório. |

O estado de espera usa os dois bloqueios do checkpoint existente. Quando a infraestrutura aprovada estiver disponível, registrar a evidência sanitizada, validar novamente os gates da tarefa e atualizar o estado por PR em rascunho com CI no SHA exato. Só depois o RADES pode selecionar e reservar a tarefa do novo checkpoint. Reusar a política de espera e a automação já existentes.
