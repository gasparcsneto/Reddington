# Conclusão vertical do Studio

A auditoria documental tem como base a árvore integrada `eea7cdc731820de867e5ef79ce87a682de36e6e4`. Os totais abaixo contam linhas completas em relação a todas as linhas de cada referência. Uma melhoria parcial não conta como conclusão. A matriz oficial é sempre a do SHA já integrado à consolidação.

| Origem | Catalogadas | Completas | Parciais | Ausentes | Conclusão integral |
| --- | ---: | ---: | ---: | ---: | ---: |
| n8n | 92 | 20 | 60 | 9 | 21,74% |
| Cloudroom | 59 | 5 | 34 | 16 | 8,47% |
| Hermes Agent | 90 | 20 | 43 | 24 | 22,22% |
| Total | 241 | 45 | 137 | 49 | 18,67% |

As 9 linhas fora do plano e a linha não verificada entram no denominador. Os marcos são 75, 100, 125, 150, 175, 200 e todas as funcionalidades autorizadas. Nenhuma linha muda de estado só porque recebeu um PR ou passou um teste isolado.

## Inventário e tarefas

O [plano RADES complementar](studio-parity-closure-plan.json) registra as 137 linhas parciais, as evidências atuais, as lacunas, os arquivos confirmados por revisão, as dependências, os riscos, o custo relativo e os ensaios de aceitação. Os [registros de revisão](studio-parity-closure-notes.tsv) fixam cada requisito ao respectivo ID no snapshot, inclusive quando uma linha deixa de ser parcial. Arquivos ausentes nas evidências do SHA constam separadamente. O método é documental. Validação funcional de cada requisito pertence à tarefa que o conclui.

As 80 tarefas executáveis passam pelo ledger SQLite já usado pelo RADES. A lista `deferred` identifica gates ou dependências ainda indisponíveis e fica fora da fila executável. Cada tarefa elegível ainda requer reserva e revisão de alterações de outros agentes. O plano operacional de 148/150 é independente. A qualificação do Hermes e o PostgreSQL entre hosts continuam com os gates originais.

O índice percorre os 55 commits preservados e mapeia contribuições candidatas. O mapa associa, por exemplo, recuperação do DLQ às fases 172–174-R, busca de mensagens à 178-R, anexos do Chat publicado à 202-R e controle do processo MCP stdio às 203–205-R. A evidência histórica não aprova reutilização, nem transfere a CI para outra árvore. A 172-R segue sujeita à decisão anterior de inelegibilidade. Cada candidato exige verificação de dependências, reserva, diff, autorização, testes e revisão no SHA que será integrado.

## Execução e relatório

Para regenerar o plano, o checkout precisa incluir o SHA auditado e o histórico da branch preservada `claude/qualification-226-individual-retention-reconciled-359`. Um clone raso precisa buscar ambos os históricos antes de comparar as evidências.

```sh
mkdir -p .rades
python3 -B -m rades.studio_parity > .rades/studio-parity-closure.generated.json
cmp .rades/studio-parity-closure.generated.json docs/rades/studio-parity-closure-plan.json
python3 -B -m rades.ledger --db .rades/studio-parity-closure.sqlite init docs/rades/studio-parity-closure-plan.json
python3 -B -m rades.studio_parity --compare SHA_INTEGRADO
```

Use um ledger complementar privado, com reserva à prova de concorrência. Registre o PR, a revisão aprovada, ambos os eventos da CI e a árvore integrada antes de atestar uma conclusão. O comparador informa completas, parciais, ausentes, percentuais por plataforma, transições e regressões. Registre impedimentos humanos ou ambientais, e selecione o próximo lote pelo conjunto de dependências e riscos.

O primeiro recorte é `PARITY-H13`. Perfis e nós Agent já compartilham o controle de presets. A conclusão adiciona o registro por workspace e mantém as listas já salvas em revisões imutáveis. O candidato propõe a promoção de uma linha de Hermes, sujeita às verificações de Canvas e Chat, autorização, CI e integração. O próximo recorte deve ser selecionado do ledger depois da promoção, sem repetir as 55 fases em outra implementação.
