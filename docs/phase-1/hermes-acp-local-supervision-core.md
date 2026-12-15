# Reserva e isolamento do supervisor Hermes ACP

O incremento C35 divide a supervisão em três entregas. A fundação
implementa reserva exclusiva, aplicação de limites antes do lançamento,
recuperação da reserva e relay local. A integração operacional vai
compor essas peças com o broker no CLI. A qualificação da rota exige
um executor Linux com cgroup v2 delegado e área de escrita privada
de até 64 MiB.

## Reserva e recuperação

O operador fornece um cgroup pai delegado com os controladores CPU,
memória e processos habilitados, dois diretórios privados separados
para estado e trabalho e uma quota para o segundo diretório. O
preflight recusa raiz do host, montagem somente leitura, controles
ausentes ou uma área de trabalho maior que a quota. O comando de
checagem só lê a configuração. Na ativação, o supervisor aplica os
limites da tentativa, lê os valores de volta e verifica o controle de
encerramento coletivo antes de lançar qualquer executável.
[Código](../../integrations/acp_supervision.py) · [Limites](hermes-acp-local-boundary.md)

A trava exclusiva representa um slot por diretório de estado. A
reserva privada registra o nome aleatório da tentativa, o cgroup pai
e a raiz de trabalho antes de criar os recursos. Cada lançador grava
seu PID em `cgroup.procs` antes de executar o programa alvo e fecha
o descritor do controlador. No encerramento, o controlador fecha a
admissão, sinaliza os lançadores conhecidos, usa `cgroup.kill` e
aguarda `populated 0`. A reserva permanece registrada enquanto houver
dúvida sobre a árvore, os sockets ou o perfil. A retomada reconcilia
somente o registro da mesma instalação. O controlador fica fora do
cgroup da tentativa.

Os testes locais usam processos reais e arquivos de controle
sintéticos para verificar exclusão mútua, aplicação e leitura de
limites, descritores, retenção e reconciliação. O ensaio de segurança
do executor consultou a montagem real e recebeu `cgroup_read_only`.
[Testes](../../tests/test_acp_supervision.py) · [Evidência](evidence/hermes-acp-supervision-core.json)

```sh
python3 -m integrations.acp_supervision --check-cgroup /sys/fs/cgroup
python3 -m unittest discover -s tests -p 'test_acp_supervision.py' -v
```

## Transporte com processos reais

O ensaio sintético usou o Hermes ACP e o llama.cpp fixados em cápsulas
Bubblewrap distintas. O Hermes viu somente loopback e o socket de
entrada do broker. O relay encaminhou os bytes para esse socket fixo,
e o broker validou a janela antes da geração. O socket do modelo
ficou fora das montagens da cápsula Hermes. Cada modo usa perfil
descartável e uma geração com zero schemas de ferramentas.
[Relay](../../integrations/acp_relay.py) · [Ensaio](../../tests/hermes_acp_governed_probe.py)

A conclusão entregou sete fragmentos. O broker observou 552 tokens de
entrada e 8 de saída na resposta final do modelo. No modo de
cancelamento, o Hermes retornou `cancelled` após o pedido disparado
no primeiro fragmento. O broker registrou stream interrompido e
removeu o socket de entrada. As duas operações foram ensaios de
transporte. [Registro](evidence/hermes-acp-supervision-core.json)

```sh
REDDINGTON_TEST_HERMES_ARCHIVE=/path/to/hermes.tar.gz \
REDDINGTON_TEST_HERMES_VENV=/path/to/hermes-venv \
REDDINGTON_TEST_LLAMA_ARCHIVE=/path/to/llama-b7966.tar.gz \
REDDINGTON_TEST_GGUF=/path/to/SmolLM2-135M-Instruct-Q4_K_M.gguf \
python3 tests/hermes_acp_governed_probe.py --mode complete
```

Com os mesmos artefatos, `--mode cancel` solicita cancelamento ACP
após o primeiro texto. O recibo bruto do broker continua reproduzível
para examinar a corrida entre a conclusão do backend e o cancelamento
ACP. Contabilizar tokens desse turno cancelado exige evidência de
atribuição e fica fora do ensaio.

O próximo lote conecta a reserva e o preflight à rota do operador e
fixa os artefatos montados. A verificação dos limites agregados, do
cancelamento com trabalho ativo e da reabertura do slot com cgroup
real permanece no lote de qualificação. Os ensaios de transporte
ocorreram no executor com cgroup somente leitura.
