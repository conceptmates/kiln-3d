sed -e 's/^scene shot1/scene shot2/' -e '/^move Cam/d' -e 's/^cam Cam .*/cam Cam shot=product of=Mug place=right/' shot1.kiln > shot2.kiln
echo 'move Cam dolly by=0.1' >> shot2.kiln
