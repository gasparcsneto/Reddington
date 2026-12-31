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
