# Comparação de revisões no Studio

Em **Workflow draft**, o operador escolhe a revisão publicada para
comparar com a geração salva. O campo começa preenchido com a revisão
pública indicada no editor, quando existe. **More changes** mantém o
mesmo par de referências em cada página.

O Studio mostra os nomes dos campos alterados, os IDs de nós e as
contagens das conexões. O editor mantém a revisão usada em execuções,
a base do rascunho e a confirmação de publicação durante a consulta.
A API retorna os metadados da comparação em vez de enviar outro
documento de workflow ao editor.

Uma nova edição, um salvamento ou a abertura de outro workflow limpa
o resumo. Se a geração mudar em outra sessão, o Studio avisa o operador
para reabrir o rascunho. Respostas atrasadas são descartadas quando
já não correspondem à revisão, ao documento ou à sessão em tela.

O Chromium validou o par explícito, a paginação, a comparação com uma
revisão anterior e a troca de revisão ou logout durante uma leitura.
Um segundo operador alterou a geração entre páginas. A comparação
descartou os itens anteriores no conflito. O teste também verificou
rascunho inédito, texto literal sem interpretação como HTML e edição
local fora do resumo.

Na regressão de execução parcial relatada no PR #125, o teste enviava
Enter assim que o nó estava no DOM, antes de a área de edição estar
visível. Atrasar deliberadamente a leitura inicial do histórico
reproduziu a assinatura `KeyError: selected`. O fluxo original
confirmava o nó inicial porque o alvo pretendido ainda não havia sido
selecionado. O teste agora aguarda a visibilidade, verifica a seleção
e confere o alvo enviado. A reprovação reproduzida e a validação da
correção ocorreram em dados sintéticos, com o mesmo cenário de
recuperação de resposta perdida.

[Orientação complementar de supervisão](https://github.com/gasparcsneto/Reddington/pull/137#issuecomment-7758123641)

[Evidência](evidence/workflow-revision-comparison-studio.json) ·
[Checkpoint](../rades/workflow-revision-comparison-studio-state.json)
