# Continuidade 002 · ensaios n8n

Retomada em 2026-12-14 do HEAD `22e5accce2934ad87bf1826a9b0e5d59d529575f`, branch `docs/phase-0-audit`, PR #1 em rascunho. O ledger SQLite da sessão anterior estava íntegro e selecionou `F0-N8N-RUNTIME` na segunda tentativa. Os inventários, resultados upstream e métricas do primeiro piloto foram reaproveitados. [Checkpoint anterior](https://github.com/gasparcsneto/Reddington/blob/22e5accce2934ad87bf1826a9b0e5d59d529575f/docs/rades/phase-0-state.json) · [Validação anterior](../../runtime-validation.md)

## C2-ENV · configuração

Linux x86-64, cinco CPUs visíveis, Docker 29.9.2 rootless com VFS e Chromium 156.0.8078.79 em modo headless. O n8n usa a imagem amd64 3.5.6 anterior, presa ao digest `e0ecd0ca1c41f61a26187391d562ca73b9e6e92dc3a383b546457c6ba5f7972b`. A imagem executou n8n 3.5.6 sobre Node 26.13.1 e não inclui label OCI de commit. A revisão de código associada à auditoria está fixada em `e0804bab8702a0a0313b632e4180f3a3cfff4226`. [Fontes e pins](../../sources.md)

PostgreSQL 17.7, Redis 7.4.7, NATS 2.12.3 e Node 24.22.3 usam os digests completos de [lab.py](lab.py). Canvas usa SQLite. O modo queue usa PostgreSQL, Redis com AOF `everysec`, dois workers com concorrência 2 cada, lease de 6 s, renovação de 1,5 s e pesquisa de jobs parados de 3,5 s. As portas de cliente eram locais a `127.0.0.1`, via relay, pois a rede interna do Docker não publicou as portas dos serviços diretamente. Não foi usado serviço externo, credencial real ou licença paga.

O daemon atingiu 100% dos inodes ao copiar outra imagem n8n com VFS. O relay passou a usar uma imagem Node menor. Canvas, main e workers n8n rodaram como processos distintos na mesma imagem em execução, com portas e diretórios de perfil próprios. PostgreSQL, Redis e o destino sintético ficaram em contêineres separados. A tentativa de ajustar o cgroup de memória por contêiner falhou; leituras no ambiente mostraram um limite agregado de 16 GiB. Para cada processo do modo queue foi configurado heap Node de 640 MiB. Isso não equivale a limitar RSS total, CPU ou memória por worker.

## C2-UI · Canvas

| Caso | Resultado observado |
|---|---|
| Criação, movimento e conexão | Dois nós criados pelo seletor. O primeiro mudou 128 px horizontais no Canvas. Em fixture de dois nós sem aresta, saída→saída manteve zero arestas, e saída→entrada criou uma. |
| Ramificação e loop | Entradas 1, 2 e 3, com lote unitário. Ramo acima do limiar executou duas vezes, abaixo uma vez, e o nó de lotes teve quatro invocações incluindo a finalização. |
| Execução, dados e histórico | Execução manual integral bem-sucedida. Execução parcial disparada no nó Step 002 e concluída. Estado de sucesso visível no histórico. Os painéis de entrada e saída renderizaram, e a saída do nó final mostrou o campo da fixture. |
| Importação e exportação | JSON local importado após dispensar o aviso de integração opcional. O arquivo exportado continha os mesmos 10 nós e 9 conexões esperados. |
| Erro visual e subworkflow | O Canvas exibiu a mensagem sintética do Stop and Error. O workflow pai obteve o valor 314 do filho. |

| Nós | 1440 × 900 | 1024 × 768 | 390 × 844 |
|---|---:|---:|---:|
| 10 | 4.249 ms | 2.710 ms | 3.311 ms |
| 100 | 3.131 ms | 3.913 ms | 3.054 ms |
| 300 | 5.705 ms | 5.307 ms | 4.999 ms |

Uma observação por combinação, da navegação até a presença de todos os nós no DOM. O controle de enquadramento foi utilizável nas nove combinações. Variabilidade de cache, processo e concorrência do laboratório impede inferir proporcionalidade ou capacidade máxima. O viewport estreito cobre renderização e clique, sem teste de gesto, leitor de tela ou sessão de usabilidade. [Dados brutos](canvas-results.json) · [Suíte](canvas.py)

## C2-QUEUE · distribuição, falhas e efeitos

A carga usa webhook de produção e um destino interno que responde após cerca de 70 ms. O destino registra eventos em memória e protege o efeito por chave. Os workers foram identificados pelas mensagens de início do mesmo processo, e os estados pelo PostgreSQL.

| Carga | Válidas | w1 / w2 | Taxa | p50 | p95 |
|---|---:|---:|---:|---:|---:|
| 24 operações, um cliente | 24 | 12 / 12 | 7,27/s | 119,44 ms | 159,87 ms |
| 48 operações, 12 clientes | 48 | 25 / 23 | 29,96/s | 311,57 ms | 552,35 ms |

O destino observou até quatro handlers simultâneos. O RSS instantâneo de main, w1 e w2 foi, respectivamente, 426.336, 359.092 e 367.472 KiB. A carga é pequena e inclui execução do workflow, o atraso do destino e o relay. Não mede vazão máxima do Redis, valor de SLA ou isolamento multi-host.

- **Retentativa.** A fixture respondeu 503 uma vez. O nó HTTP Request repetiu a operação e o webhook terminou em HTTP 200 na segunda tentativa.
- **Duplicidade e idempotência.** Duas chamadas com a mesma chave retornaram HTTP 200. A segunda foi marcada como duplicada pelo destino. Esse controle pertencia à fixture externa, e não ao Redis ou ao n8n.
- **Worker interrompido.** w1 caiu após a confirmação do efeito e antes da resposta. O cliente esgotou 25 s, e nenhum segundo início do mesmo job foi observado. A linha ficou primeiro em `running` e, numa leitura posterior depois do ensaio de Redis, em `crashed`, com filas ativa e em espera vazias. Não foi possível isolar o momento ou a causa da transição. Uma nova chamada explícita com a chave retornou HTTP 200 e foi reconhecida como duplicada, com uma única confirmação do efeito.
- **Redis parado e retornado.** Após a parada, uma chamada iniciada durante a interrupção levou 6.126 ms e completou em HTTP 200 depois de reiniciar o mesmo contêiner com AOF. A chamada seguinte levou 136 ms e também passou. O PostgreSQL conservou os sucessos anteriores e registrou os novos. O teste não equivale a perda de disco, failover, partição de rede ou perda de energia.

As primeiras tentativas de instrumentação expuseram o proxy configurado para o HTTP Request e um destino sintético ainda ausente da rede. O ajuste foi restringir a exceção de proxy aos nomes do laboratório e iniciar a fixture. O total histórico do banco inclui 25 erros dessa preparação. As 72 operações válidas da tabela foram contabilizadas separadamente. [Cargas e estados](queue-results.json) · [Revisita e replay](queue-followup.json) · [Suíte](queue_probe.py)

## C2-EDITION · verificação independente após os ensaios

A API autenticada do laboratório identificou `Community`, sem identificador de plano pago, com dez indicadores Enterprise selecionados em `false`, incluindo SAML, OIDC, armazenamento de segredos externos, source control e visualização de workers. Queue mode funcionou nesse mesmo ambiente. A observação delimita a edição instalada e complementa as fontes comerciais. Licenças pagas, regiões e elegibilidade por provedor continuam fora do escopo do laboratório. [Indicadores sanitizados](community-results.json) · [Comparação de edições](../editions.md)

## Reprodução e cache

A partir deste diretório, obtenha as cinco imagens por digest identificadas em `lab.py`. Use Python 3.12, Playwright com Chromium e a dependência `flatted@3.4.2` acessível via `REDDINGTON_FLATTED`. Os clientes da comparação de armazenamento são `psycopg[binary]==3.3.3`, `redis==7.3.0` e `nats-py==2.14.0`. O script usa o socket Docker gerenciado e cria somente recursos descartáveis com marca `continuity-002`.

```sh
python3 lab.py queue
python3 canvas.py
python3 queue_probe.py
python3 storage_bench.py --jobs 200 --rounds 3
python3 lab.py stop
```

Rode as três suítes em sequência se precisar comparar tempos. Para nova inspeção de um caso do Canvas, passe o nome da entrada JSON a `canvas.py`. O caso substitui só sua entrada no estado de saída local. As observações do laboratório são distintas das suítes upstream registradas na rodada anterior. O [manifesto de evidência](evidence-cache.json) vincula hashes de fixtures, scripts, resultados e referências reutilizadas.

Para repetir a revisita após uma falha de worker, compare `bull:jobs:active` e `bull:jobs:wait` no Redis com as linhas da fixture na tabela `execution_entity` do PostgreSQL. Use o estado sintético em `sink()` para recuperar a chave interrompida e envie-a de novo com `hook(key)` no módulo `queue_probe`. A segunda entrega esperada é registrada à parte, sem contar como recuperação automática da fila.
