# Desenvolvimento paralelo do Studio

O [plano piloto](studio-parallel-pilot-plan.json) usa um ledger SQLite complementar com até três implementadores. O coordenador separa as tarefas por dependências, arquivos e componentes. O revisor entra quando há um candidato ou um risco a examinar. Validação e atestação seguem os mecanismos determinísticos existentes. O plano operacional de 150 tarefas permanece independente. O turno real isolado do Hermes e a promoção PostgreSQL H1–H7 entre hosts independentes continuam sujeitos aos gates originais.

## Reserva e retomada

Inicie a coordenação no ambiente Cloud autorizado, em um checkout limpo. Crie o banco e os arquivos de lease em um diretório privado. Use uma worktree por implementador. Revise alterações de outras linhas antes de distribuir as tarefas.

```sh
umask 077
mkdir -p .rades/studio-parallel
python3 -B -m rades.parallel --db .rades/studio-parallel/ledger.sqlite init docs/rades/studio-parallel-pilot-plan.json
python3 -B -m rades.parallel --db .rades/studio-parallel/ledger.sqlite status
python3 -B -m rades.parallel --db .rades/studio-parallel/ledger.sqlite claim studio-1 "Restaurar o comportamento documentado" --seconds 3600 --lease-file .rades/studio-parallel/studio-1.json
```

A seleção respeita prioridade, dependências, tarefas adiadas, o limite de implementadores e conflitos de recursos. Declare no plano as subárvores, arquivos e componentes afetados. Registre o checkpoint antes de expandir o escopo reservado. A reserva autoriza o trabalho da fila no banco local. O controle de permissões do Código Cloud, do Git e do GitHub continua aplicável.

Ao recuperar uma tarefa expirada, verifique o diff e o checkout do executor anterior. Use o checkpoint sanitizado e faça a transição registrada antes da reserva seguinte. Retenha as referências a decisões, aceitação, alterações em contratos e resultados de validação no ledger. Guarde leases e bancos fora dos commits e logs públicos.

O fence protege as transições do ledger. Reconciliar uma lease antes de repassar o trabalho também exige confirmar que o executor anterior parou ou isolar sua worktree.

## Contexto por tarefa

O pacote de contexto usa o commit fixado e a lista de caminhos revisados pelo coordenador. Pode incluir referências por hash ou trechos limitados por linha ou pesquisa textual. O pedido inclui ID, objetivo, aceitação, dependências, referências de evidência, restrições e orçamento. O limite de bytes controla a saída da ferramenta. O número de tokens deve vir da telemetria quando houver medição.

```sh
python3 -B -m rades.context_packet --sha "$(git rev-parse HEAD)" \
  --request .rades/studio-parallel/task.json --allow rades/ledger.py
```

As seleções aceitam `path`, um intervalo `start` e `end` ou um termo `needle` e raio opcional. Passe uma opção `--allow` para cada arquivo aprovado. O orçamento de tokens e de chamadas do pedido é metadado nesta etapa.

## Validação e integração

Cada implementador execute testes dirigidos de sua tarefa. O coordenador revise e componha as mudanças relacionadas em uma árvore candidata. Use `rades.smoke_checkpoint` para preservar resultados locais do mesmo SHA, binário e workflow após uma interrupção. Aplique os gates de integração em `consolidate/v0.1-editor`. Confira o head do PR, o delta da base viva, as duas CIs do SHA exato e os comentários, as revisões e as discussões inline. Após integrar, confira a árvore e registre o recibo. [Validação e retomada](ci-continuity.md)

## Orçamento de despacho compartilhado

Para qualificar um lote medido, inclua `budget` com `tokens` e `model_calls` no plano e em cada tarefa. Declare zero nos dois campos para uma tarefa comprovadamente sem chamadas. Os limites são inteiros e o banco vincula o orçamento ao hash do plano. Para trocar de plano, mantenha o banco anterior para reconciliação e inicie outro banco complementar.

O agendador retém a alocação quando reserva a tarefa. Só confirma consumo com uma observação sanitizada após o término, adiamento ou expiração da reserva. Uma observação usa `source`, `tokens`, `model_calls` e um identificador `receipt` para localizar a evidência. Use `provider_reported` quando os contadores vêm da execução e `no_model_calls` quando há evidência de execução determinística sem chamadas. Uma estimativa continua no comparador do piloto.

```sh
python3 -B -m rades.parallel --db .rades/studio-parallel/ledger.sqlite status
python3 -B -m rades.parallel --db .rades/studio-parallel/ledger.sqlite reconcile \
  .rades/studio-parallel/observation.json --lease-file .rades/studio-parallel/studio-1.json
python3 -B -m rades.parallel --db .rades/studio-parallel/ledger.sqlite limit 1
```

Se uma reserva termina ou expira sem a observação indispensável, investigue a execução anterior e mantenha o arquivo privado de lease para conciliar aquele gasto. Reenviar o mesmo recibo preserva o saldo. Excesso confirmado de orçamento suspende novos despachos. A redução de vagas vale para as próximas reservas e mantém as tarefas que já detêm uma lease.

O Codex CLI instalado expõe JSONL em `codex exec --json` e o schema local do app-server descreve contadores por thread e turno. A medição de chamadas exige sua própria evidência. A instrumentação deve usar os registros do executor autorizado e tratar contadores ausentes como indisponíveis.

### Conciliar um turno Codex

```sh
python3 -B -m rades.parallel --db .rades/studio-parallel/ledger.sqlite reconcile-codex \
  .rades/studio-parallel/codex-usage.json --lease-file .rades/studio-parallel/studio-1.json
```

Use um arquivo privado com a projeção numérica de um único turno. O executor autorizado precisa capturar `baseline` imediatamente antes do despacho, com o `threadId` e os contadores cumulativos em `total`. Mantenha a thread exclusiva para a reserva durante a captura. Em `notifications`, retenha em ordem somente `method` e os parâmetros do mesmo turno. Para `thread/tokenUsage/updated`, inclua `threadId`, `turnId` e `tokenUsage.total`. Encerre com `turn/completed` e os campos `threadId`, `turn.id` e `turn.status`. Em cada `total`, preserve `inputTokens`, `outputTokens`, `cachedInputTokens`, `reasoningOutputTokens` e `totalTokens`.

Vincule `binding` ao `id`, `worker` e `fence` da reserva. Informe o `turn_id` e forneça `calls` com `threadId`, `turnId` e `model_calls` de um contador independente do executor. A diferença de `totalTokens` é conciliada uma vez por par thread e turno. O comando aceita somente um turno concluído e exige a evidência completa. Uma captura incompleta, um turno interrompido ou a falta de uma contagem independente mantém a reserva pendente. A interface nativa ainda precisa ser qualificada como fonte dessa captura. Use os testes sintéticos para verificar o contrato sem abrir chamadas de modelo.

## Medição do piloto

Compare rodadas com um manifesto de equivalência revisado, critérios de aceitação idênticos e a mesma definição de conclusão. Só conte uma funcionalidade quando a matriz integrada refletir a entrega. Registre tempo de parede, espera, CI, reconciliação, uso de CPU e memória, chamadas de modelo, conflitos, retrabalho e regressões quando houver dados. Separe tokens contabilizados pelo provedor, estimativas e valores indisponíveis. As taxas de produtividade do produto exigem rodadas comparáveis e entregas integradas.

```sh
python3 -B -m rades.pilot_metrics < pilot-observations.json
```

O arquivo recebe os registros `sequential` e `parallel`, com `mode` e `workload_sha256` em cada lote. Use `elapsed_ms`, `completed_features` e os demais contadores somente para observações registradas. A ferramenta retorna taxas nulas quando falta seu denominador ou a cobertura de tokens.

```sh
python3 -B -m rades.benchmark_parallel 1
python3 -B -m rades.benchmark_parallel 3
```

Execute cada configuração em um processo independente. O ensaio usa as mesmas 12 tarefas sintéticas, com espera controlada de 80 ms e reserva exclusiva. Ele mede o tempo de parede, CPU e memória do processo do coordenador. O benchmark de desenvolvimento real, incluindo CI e tokens contabilizados, tem um conjunto de observações próprio.

Comece com o teto três e reduza a concorrência diante de conflitos, saturação, regressões ou fila de integração acumulada. Configurações de cinco e oito exigem uma nova comparação com evidência de ganho. O piloto local coordena processos com o mesmo banco. Sessões em executores isolados exigem reserva comum e uma forma autorizada de acionamento. O GitHub registra decisões e evidências. As sessões nativas abertas pelo coordenador têm ciclo de vida próprio.
