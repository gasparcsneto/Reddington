# Especificação da prova multi-host PostgreSQL

**Estado.** Protocolo de experimento. A qualificação local usa um banco
PostgreSQL 17.12 por socket Unix. O executor atual disponibiliza uma
instância Cloud para o trabalho, sem vinculação de identidades de saída
ou credenciais para uma segunda máquina. A execução exige topologia,
rede privada e identidades autorizadas. SQLite fica como padrão do
Reddington, e o gate de promoção PostgreSQL continua aberto.

## Hipótese e topologia

A hipótese é que workers em hosts distintos podem compartilhar uma
autoridade durável do PostgreSQL e preservar a semântica do port puro
durante perda de processo e de conexão. O limite é workflow IR 1 com nós
manual e set, payloads sintéticos, dois hosts Linux descartáveis e três
papéis técnicos. Um host executa o PostgreSQL descartável e um worker.
O segundo executa o coordenador e outro worker. Para medir a mesma
fronteira de transporte, o acesso PostgreSQL de cada cliente usa TCP
privado com TLS autenticado, inclusive no host do banco. O acesso
local direto anterior continua como referência da mesma máquina.

O plano fixa a versão do PostgreSQL, o SHA do adaptador e as configurações
de durabilidade. Testa primeiro uma autoridade de banco. Replicação e
failover de nó do banco constituem um cenário posterior com topologia
e garantias próprias.

## Condições de execução

- Usar hosts e rotas aprovados, sem listener público, com tráfego permitido
  somente entre os componentes do ensaio e destinos previstos no plano.
- Usar conexões TLS com validação do certificado e do nome do servidor.
  Prover identidade própria para o coordenador e para cada processo de
  worker. Prover papel separado para migração. O broker associa a
  identidade autenticada à concessão e os workers conservam acesso
  SQL somente leitura.
- Guardar credenciais no mecanismo aprovado e registrar somente
  SHA, configuração sanitizada, classe de erro e identidade lógica.
  Excluir credenciais de comandos, arquivos versionados, logs e artefatos.
- Fixar e registrar limites de CPU, RAM, conexões, concorrência, fila e
  tempo de operação. A seleção explícita de PostgreSQL precisa falhar
  fechada com configuração inválida. Conferir o comportamento padrão
  SQLite pelo entrypoint correspondente.
- Confirmar antes do ensaio os limites de gasto, o responsável por
  interromper cada cenário, a janela e a limpeza. A execução usa dados
  sintéticos e recursos descartáveis autorizados.

## Casos e aceitação

| Caso | Sequência controlada | Critério |
| --- | --- | --- |
| H1 · dois workers | Admitir o mesmo grafo observado localmente com carga crescente. | Distribuição entre os hosts e uma conclusão persistida por etapa. |
| H2 · conexão perdida na admissão | Fechar o cliente em torno do commit controlado e repetir a mesma chave. | Mesmo recibo em replay idempotente ou uma única admissão após reenvio. |
| H3 · interrupção do worker | Encerrar só o processo de teste após claim. | Novo epoch ao expirar, recusa de resultado tardio, preenchimento do checkpoint e evento terminal único. |
| H4 · perda da rota privada | Suspender e restaurar a rota do worker durante um lease, com banco disponível. | Erro limitado e sanitizado, reconhecimento da expiração pela autoridade, reconexão pelo canal aprovado e histórico íntegro. |
| H5 · parada do banco | Parar só o banco descartável, depois reabrir o mesmo volume. | Erro de disponibilidade, startup fail-closed, preservação de recibo, principal, epoch e eventos e retomada com autoridade correta. |
| H6 · isolamento de identidade | Exercitar solicitações defensivas por papéis válidos distintos, incluindo revogação. | Uma identidade não adquire autoridade a partir de um rótulo no payload. Estado e eventos permanecem intactos em operações recusadas. |
| H7 · saturação | Aumentar carga até o limite aprovado e liberar capacidade. | Backpressure determinado, reutilização idempotente no limite e métricas dentro dos limites do ambiente. |

Cada caso usa três repetições iniciais. Registrar quantos runs e eventos
foram aceitos em cada repetição, a presença de duplicação, erros,
reconciliação e número de epochs. Distinguir reatribuição de um lease
de múltiplos commits para sua conclusão. O contrato prevê possível
reprocessamento de nós puros após expiração. Efeitos externos e garantias
de exatamente uma vez ficam fora da prova.

## Métricas e decisão

Usar a [carga comparável local](distributed-postgres-pure-port-benchmark.md)
como ponto de partida. Preservar grafo, quantidade de dados, política
de sincronização e configuração de limite. Registrar RTT, latência p50
e p95 de admissão e de submissão à conclusão, vazão, CPU, RAM, conexões,
fila e taxa de erros. Conservar contadores separados por host e separar
debug de release.

Medir RTO e perda de estado por cenário. Reportar tempo até o banco
aceitar conexão, espera relacionada ao lease e tempo até a conclusão
durável como valores distintos. No cenário de queda do worker, usar
como limiar preliminar 10 s da interrupção até a conclusão recuperada
para a carga inicial e um lease de 5 s. No cenário de queda do banco,
o mesmo limiar preliminar começa no retorno da autoridade disponível.
A duração total da indisponibilidade tem sua própria medida. Esses são
critérios propostos, sujeitos ao orçamento de latência e à topologia
efetivamente autorizada. Os invariantes de integridade são obrigatórios
em todos os casos.

## Gate operacional

O protocolo pode avançar quando houver dois hosts de teste autorizados,
rota privada, autoridade responsável pelo provisionamento, identidades
segregadas, mecanismo aprovado de credenciais e orçamento confirmado.
O laboratório autorizado no GitHub Actions satisfez o protocolo com
21 repetições em dois hosts independentes. A conclusão se aplica ao
experimento sintético. SQLite continua padrão, a promoção em produção
preserva seus critérios e o gate do Hermes permanece independente.
[Qualificação operacional](distributed-postgres-tailnet-lab.md#qualificação-operacional-concluída)

[ADR 0032](../decisions/0032-optional-postgres-queue-adapter.md) ·
[Parecer local](distributed-postgres-lab-qualification-review.md) ·
[Benchmark dos ports](distributed-postgres-pure-port-benchmark.md) ·
[Checkpoint](../rades/distributed-postgres-multihost-experiment-spec-state.json)
