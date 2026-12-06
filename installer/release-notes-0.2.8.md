## Novidades da 0.2.8

**Correções no vídeo**
- Vídeo travando depois de um tempo assistindo, até recarregar a página: o telinha mandava os quadros mais rápido do que a internet de quem assiste aguentava, e eles iam se acumulando no caminho. Agora o navegador confirma cada quadro recebido e só seguem poucos por vez. Em conexão lenta chegam menos quadros por segundo, mas sempre a imagem atual, sem atraso acumulado.
- A qualidade automática voltava a subir só para quem estava com o som ligado. Quem assistia no mudo ia perdendo qualidade a cada oscilação da rede até ficar em 5 quadros/s. Agora ela volta sozinha quando a conexão melhora.
- O player não congela mais se o navegador empacar ao mostrar um quadro (pode acontecer depois de a placa de vídeo reiniciar ou de a aba ficar em segundo plano).

## Como instalar

1. Baixe o **`telinha-0.2.8-x64.msi`** aqui embaixo, em *Assets*.
2. Feche o telinha se ele estiver aberto (e pare a transmissão, se houver uma).
3. Dê dois cliques no instalador. Se aparecer **"O Windows protegeu o computador"**, clique em **Mais informações → Executar assim mesmo** (o instalador ainda não tem assinatura digital).

Ele substitui a versão anterior automaticamente. Quem só vai **assistir** não precisa instalar nada: basta abrir o link no navegador.

Requisitos: Windows 10 ou 11 (64 bits). Som por aplicativo: Windows 10 versão 2004 ou mais nova.
