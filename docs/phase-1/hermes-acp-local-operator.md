# Rota Hermes ACP do operador local

O CLI `integrations.acp_operator` liga reserva, cápsula do modelo,
broker e cápsula do Hermes em um único turno textual. A ativação exige
cgroup v2 delegado, diretórios separados de estado e escrita, um
bundle em montagem somente leitura e o SHA-256 do manifesto aprovado
pelo operador. A entrada é lida apenas depois de o modelo, o broker e
a sessão ACP estarem prontos. [CLI](../../integrations/acp_operator.py) ·
[Manifesto](../../integrations/acp_manifest.py)

O modelo escuta por socket Unix. O Hermes tem apenas a interface
loopback, com um relay que aponta para o socket frontal do broker.
Os processos auxiliares são lançados na reserva do mesmo cgroup. O
modelo, os sockets e o estado ficam fora das montagens de runtime
compartilhadas. As áreas graváveis de `/tmp` e dos perfis ficam na quota
da tentativa. O cliente recebe texto provisório durante o turno.
O evento final só é emitido após encerramento dos processos e limpeza
confirmada. Ctrl+C solicita cancelamento à cápsula e permite ao
supervisor encerrar a árvore caso o ACP demore a responder.

## Configuração do bundle

O layout v1 usa quatro diretórios, todos inventariados.

| Diretório | Conteúdo aprovado |
| --- | --- |
| `hermes/` | Snapshot Hermes `0d1146454c1f98757ec420f14ab480c29dc8367e` com o adaptador ACP. |
| `python/` | CPython 3.14 com `bin/python3.14` e biblioteca padrão. |
| `venv/` | Ambiente ACP revisado a partir do lock Hermes. `bin/python` é arquivo executável. `pyvenv.cfg` aponta `home` para o `python/bin` absoluto do bundle e usa `include-system-site-packages = false`. |
| `model/` | `llama-server` b7966, suas bibliotecas locais e `model.gguf` com o SmolLM2 já fixado. |

Prepare arquivos regulares sem symlinks e sem permissão de escrita por
grupo ou outros usuários, sob propriedade do operador ou de root.
Monte os artefatos aprovados como somente leitura, fora dos runtimes
do sistema compartilhados com as cápsulas. O manifesto fica fora
do bundle. Ele registra `version: 1`, `hermes_commit`, `model_policy`
e `files`. O mapa `files` associa todos os caminhos relativos de
arquivos ao SHA-256 de seu conteúdo. `model_policy` registra
`version: 1`, alias, build, janela e hash do template, conforme o
pré-teste de socket. O SHA-256 dos bytes desse manifesto é o valor
fornecido em `--approved-sha256`. A aprovação do inventário vem do
operador. A verificação em execução compara o bundle inteiro com
esse inventário, incluindo os binários fixados do modelo e seus pesos.
[Hashes de referência](evidence/hermes-acp-unix-preflight.json)

```sh
python3 -m integrations.acp_operator --check \
  --cgroup /sys/fs/cgroup/reddington-delegated \
  --state /path/to/private-state \
  --scratch /path/to/private-scratch \
  --bundle /path/to/read-only-bundle \
  --manifest /path/to/approved-manifest.json \
  --approved-sha256 "$approved_manifest_sha256"
```

A checagem acima verifica os pré-requisitos estáticos. Para um turno,
use os mesmos argumentos sem `--check` e forneça o prompt UTF-8 em
stdin com EOF, limitado a 4.096 bytes. O CLI negocia ACP e transmite
o resultado em NDJSON. O token accounting do sucesso vem do recibo
terminal do broker. Cancelamento e falha não são contabilizados como
turnos concluídos.

## Validação e continuidade

A fixture local roda a composição real do turno com o Hermes e o
GGUF fixados em cápsulas separadas. Ela usa um lançador de teste
em vez de delegação de cgroup e deixa a verificação do manifesto
para testes específicos de inventário, conteúdo e limites. O comando
do operador recusou ativação e aguardava delegação do cgroup
neste executor. A qualificação agregada continua aberta.
[Teste de composição](../../tests/acp_operator_local_probe.py) ·
[Evidência](evidence/hermes-acp-operator.json)

O RADES selecionou como trabalho independente o contrato de retenção
de memória por perfil. A qualificação Hermes permanece requisito
para disponibilizar o provedor ACP a perfis.
[Checkpoint](../rades/hermes-acp-local-operator-state.json)
